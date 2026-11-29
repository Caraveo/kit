//! Optional shader authoring through KIT's existing Rex account.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use kit_rex::{ChatEvent, ChatRequest, Message, Role, Update, Worker};

const MAX_REPLY: usize = 1024 * 1024;
const INSTRUCTIONS: &str = "Write a self-contained WGSL shader for KIT. Return the shader in a fenced ```wgsl code block. Explain any limitations. Do not assume bindings or engine APIs that were not provided. Request: ";

#[derive(Default)]
pub struct Rex {
    worker: Option<Worker>,
    connected: bool,
    busy: bool,
    prompt: String,
    reply: String,
    candidate: Option<String>,
    status: String,
    cancel: Arc<AtomicBool>,
    failed: bool,
    completed: bool,
}

impl Drop for Rex {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn candidate(reply: &str) -> Result<String, String> {
    let start = reply.find("```wgsl").ok_or("Rex did not return a fenced WGSL block")? + "```wgsl".len();
    let code = reply[start..]
        .strip_prefix("\r\n")
        .or_else(|| reply[start..].strip_prefix('\n'))
        .ok_or("The WGSL code fence must start on its own line")?;
    let end = code.find("```").ok_or("The WGSL code block is incomplete")?;
    let code = code[..end].trim();
    kit_shaders_compiler::compile_source(code).map_err(|error| format!("Generated WGSL is invalid: {error:#}"))?;
    Ok(code.to_owned() + "\n")
}

impl Rex {
    fn connect(&mut self) {
        let Some(dir) = std::env::var_os("KIT_CIRCUIT_CONFIG_DIR") else {
            self.status = "Open Shaders from KIT and sign in to Rex in the main editor first.".into();
            return;
        };
        let token = kit_rex::TokenStore::new(std::path::PathBuf::from(dir).join("rex_token")).load();
        if token.is_none() {
            self.status = "Sign in to Rex in the main KIT editor first, then connect here.".into();
            return;
        }
        let worker = Worker::new(kit_rex::Client::new(kit_rex::api_base(), token));
        worker.connect();
        self.worker = Some(worker);
        self.status = "Connecting to Rex…".into();
    }

    fn ask(&mut self) {
        let Some(worker) = &self.worker else { return };
        let prompt = self.prompt.trim();
        if prompt.is_empty() || !self.connected || self.busy {
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.reply.clear();
        self.candidate = None;
        self.failed = false;
        self.completed = false;
        self.busy = true;
        self.status = "Rex is responding…".into();
        worker.chat(
            ChatRequest {
                mode: "buddy".into(),
                messages: vec![Message { role: Role::User, content: format!("{INSTRUCTIONS}{prompt}") }],
                context: None,
                stream: true,
            },
            self.cancel.clone(),
        );
    }

    fn updates(&mut self) {
        let Some(worker) = self.worker.as_mut() else { return };
        let mut connection_failed = false;
        for update in worker.updates() {
            match update {
                Update::Connected(base) => {
                    worker.set_base(base);
                    self.connected = true;
                    self.status = "Connected. Your prompt will be sent to Rex.".into();
                }
                Update::Chat(ChatEvent::Delta(text)) if !self.failed => {
                    if self.reply.len().saturating_add(text.len()) > MAX_REPLY {
                        self.cancel.store(true, Ordering::Relaxed);
                        self.failed = true;
                        self.status = "Rex's reply exceeded the size limit.".into();
                    } else {
                        self.reply.push_str(&text);
                    }
                }
                Update::ChatFailed(error) => {
                    self.failed = true;
                    self.status = format!("Rex request failed: {}", error.message);
                }
                Update::Chat(ChatEvent::Done { .. }) => self.completed = true,
                Update::ChatEnded => {
                    self.busy = false;
                    if !self.failed {
                        match if self.completed {
                            candidate(&self.reply)
                        } else {
                            Err("Rex's reply ended before completion".into())
                        } {
                            Ok(code) => {
                                self.candidate = Some(code);
                                self.status = "WGSL validated. Review the reply before applying it.".into();
                            }
                            Err(error) => self.status = error,
                        }
                    }
                }
                Update::Failed(error) => {
                    self.status = format!("Rex connection failed: {}", error.message);
                    connection_failed = !self.connected;
                }
                _ => {}
            }
        }
        if connection_failed {
            self.worker = None;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, code_dirty: bool) -> Option<String> {
        self.updates();
        if self.busy || (self.worker.is_some() && !self.connected) {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        ui.heading("Rex");
        ui.label("Describe a shader. Project files are not sent to Rex.");
        if !self.connected && ui.add_enabled(self.worker.is_none(), egui::Button::new("Connect to Rex")).clicked() {
            self.connect();
        }
        ui.add(egui::TextEdit::multiline(&mut self.prompt).hint_text("Describe your shader").desired_rows(3));
        if ui
            .add_enabled(self.connected && !self.busy && !self.prompt.trim().is_empty(), egui::Button::new("Ask Rex"))
            .clicked()
        {
            self.ask();
        }
        if self.busy && ui.button("Stop").clicked() {
            self.cancel.store(true, Ordering::Relaxed);
            self.failed = true;
            self.candidate = None;
            self.status = "Stopping Rex. The request may still be charged.".into();
        }
        ui.label(&self.status);
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            ui.label(&self.reply);
        });
        if ui
            .add_enabled(self.candidate.is_some() && !self.busy && !code_dirty, egui::Button::new("Use validated WGSL"))
            .on_disabled_hover_text("Save or discard unsaved code before applying a reply")
            .clicked()
        {
            return self.candidate.clone();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn generated_code_must_be_complete_and_validate() {
        let valid = "An explanation.\n```wgsl\n@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }\n```";
        assert!(candidate(valid).unwrap().contains("fs_main"));
        assert!(candidate("```wgsl\nnot wgsl\n```").is_err());
        assert!(candidate("```wgsl\n@fragment").is_err());
        assert!(candidate("```text\nnot wgsl\n```").is_err());
    }

    #[test]
    fn rex_stream_is_validated_before_becoming_a_candidate() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                let headers = String::from_utf8_lossy(&request[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            sender.send(String::from_utf8(request).unwrap()).unwrap();
            let code = "```wgsl\n@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }\n```";
            let body = format!("data: {}\n\ndata: {{\"done\":true}}\n\n", serde_json::json!({"delta": code}));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let mut rex = Rex::default();
        rex.worker = Some(Worker::new(kit_rex::Client::new(format!("http://{address}"), None)));
        rex.connected = true;
        rex.prompt = "make a color".into();
        rex.ask();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while rex.busy && std::time::Instant::now() < deadline {
            rex.updates();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!rex.busy, "Rex did not complete");
        assert!(rex.candidate.as_deref().is_some_and(|code| code.contains("fs_main")), "{}", rex.status);
        let request = receiver.recv().unwrap();
        assert!(request.contains("make a color"));
        assert!(!request.contains("kit.project"));
        server.join().unwrap();
    }
}
