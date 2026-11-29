fn main() -> eframe::Result<()> {
    eframe::run_native(
        "Shaders",
        eframe::NativeOptions::default(),
        Box::new(|creation| {
            kit_shaders_editor::apply_kit_theme(&creation.egui_ctx);
            Ok(Box::new(kit_shaders_editor::Editor::with_context(creation)))
        }),
    )
}
