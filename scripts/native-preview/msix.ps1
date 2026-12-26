param(
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][string]$Icon,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Publisher
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$image = [Drawing.Image]::FromFile($Icon)
try {
    foreach ($size in @(44, 50, 150)) {
        $scaled = [Drawing.Bitmap]::new($image, $size, $size)
        try {
            $scaled.Save((Join-Path $Root "logo$size.png"), [Drawing.Imaging.ImageFormat]::Png)
        } finally { $scaled.Dispose() }
    }
} finally { $image.Dispose() }
$subject = [Security.SecurityElement]::Escape($Publisher)
@"
<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
 xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
 xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
 IgnorableNamespaces="uap rescap">
 <Identity Name="AuraXLabs.AuraTermNativePreview" Publisher="$subject" Version="$Version.0" ProcessorArchitecture="x64"/>
 <Properties><DisplayName>AuraTerm Native Preview</DisplayName><PublisherDisplayName>Aura X Labs</PublisherDisplayName><Logo>logo50.png</Logo></Properties>
 <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0"/></Dependencies>
 <Resources><Resource Language="en-us"/></Resources>
 <Applications><Application Id="NativePreview" Executable="auraterm-native.exe" EntryPoint="Windows.FullTrustApplication">
 <uap:VisualElements DisplayName="AuraTerm Native Preview" Description="Standalone native preview"
 BackgroundColor="transparent" Square150x150Logo="logo150.png" Square44x44Logo="logo44.png"/>
 </Application></Applications>
 <Capabilities><rescap:Capability Name="runFullTrust"/></Capabilities>
</Package>
"@ | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $Root 'AppxManifest.xml')
