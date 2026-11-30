# Package a staged Kit folder as an unsigned MSIX for the Microsoft Store, which signs it on
# publish. The identity values come from Partner Center > Product identity; set them as the
# KIT_MSIX_NAME, KIT_MSIX_PUBLISHER and KIT_MSIX_PUBLISHER_NAME environment variables.
param(
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet("x86_64", "arm64")][string]$Arch,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$identity = @{
    Name                 = if ($env:KIT_MSIX_NAME) { $env:KIT_MSIX_NAME } else { "Kit.Editor" }
    Publisher            = if ($env:KIT_MSIX_PUBLISHER) { $env:KIT_MSIX_PUBLISHER } else { "CN=Kit Game Engine" }
    PublisherDisplayName = if ($env:KIT_MSIX_PUBLISHER_NAME) { $env:KIT_MSIX_PUBLISHER_NAME } else { "Kit Game Engine" }
}
if (!$env:KIT_MSIX_PUBLISHER) {
    Write-Warning "KIT_MSIX_PUBLISHER is not set: the MSIX uses a placeholder identity the Store will reject"
}

$layout = Join-Path ([IO.Path]::GetTempPath()) "kit-msix-$([guid]::NewGuid())"
try {
    Copy-Item -Recurse $Stage $layout
    $assets = New-Item -ItemType Directory (Join-Path $layout "Assets")
    $source = [Drawing.Image]::FromFile((Resolve-Path "$PSScriptRoot/../icons/kit-512.png").Path)
    try {
        foreach ($logo in @{ "Square44x44Logo" = 44; "Square150x150Logo" = 150; "StoreLogo" = 50 }.GetEnumerator()) {
            $bitmap = New-Object Drawing.Bitmap $logo.Value, $logo.Value
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $graphics.DrawImage($source, 0, 0, $logo.Value, $logo.Value)
            $graphics.Dispose()
            $bitmap.Save((Join-Path $assets "$($logo.Key).png"), [Drawing.Imaging.ImageFormat]::Png)
            $bitmap.Dispose()
        }
    } finally {
        $source.Dispose()
    }

    $values = $identity + @{
        Version = "$Version.0"  # The Store requires four parts with the last one 0.
        Arch    = if ($Arch -eq "arm64") { "arm64" } else { "x64" }
    }
    $manifest = Get-Content -Raw "$PSScriptRoot/AppxManifest.xml"
    foreach ($key in $values.Keys) {
        $manifest = $manifest.Replace("{{$key}}", [Security.SecurityElement]::Escape($values[$key]))
    }
    Set-Content -LiteralPath (Join-Path $layout "AppxManifest.xml") -Value $manifest -Encoding utf8

    $makeAppx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" |
        Where-Object { $_.Directory.Parent.Name -match '^\d+(\.\d+)+$' } |
        Sort-Object { [version]$_.Directory.Parent.Name } |
        Select-Object -Last 1
    if (!$makeAppx) { throw "makeappx.exe not found; install the Windows SDK" }
    & $makeAppx.FullName pack /o /d $layout /p $Output
    if ($LASTEXITCODE -ne 0) { throw "makeappx failed with exit code $LASTEXITCODE" }
    Write-Host "wrote $Output"
} finally {
    Remove-Item -LiteralPath $layout -Recurse -Force -ErrorAction SilentlyContinue
}
