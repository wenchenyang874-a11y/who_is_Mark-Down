[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Compiler,
    [Parameter(Mandatory)][string] $Portable,
    [Parameter(Mandatory)][string] $LegacyPublish,
    [Parameter(Mandatory)][string] $OutputDirectory
)
$ErrorActionPreference = 'Stop'
$portableRoot = (Resolve-Path -LiteralPath $Portable).Path
$legacy = (Resolve-Path -LiteralPath $LegacyPublish).Path
if ((Get-Item -LiteralPath "$legacy\WIMD.exe").VersionInfo.ProductVersion -ne '1.9.5') {
    throw 'The retirement list requires an original WPF 1.9.5 publish directory.'
}
$target = Join-Path $env:CARGO_TARGET_DIR 'release\wimd-native-probe.exe'
if ((Get-FileHash $target).Hash -ne (Get-FileHash "$portableRoot\wimd-native-probe.exe").Hash) {
    throw 'Unexpected native binary.'
}
$version = (Select-String -Path "$PSScriptRoot\Cargo.toml" -Pattern '^version = "(\d+\.\d+\.\d+)"$').Matches[0].Groups[1].Value
$dest = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$payload = Join-Path $dest 'payload.iss'
$retired = Join-Path $dest 'retired.iss'
$files = @{}
$lines = foreach ($file in Get-ChildItem -File -Recurse -LiteralPath $portableRoot) {
    $relative = $file.FullName.Substring($portableRoot.Length + 1)
    if ($relative -eq 'License.txt') { $relative = 'Scintilla-LICENSE.txt' }
    if ($relative -eq 'wimd-native-probe.exe') { $relative = 'WIMD.exe' }
    if ($relative -match '[{}"]' -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw $relative }
    $files[$relative] = $true
    $dir = [IO.Path]::GetDirectoryName($relative)
    if ($dir) { $dir = '\' + $dir }
    'Source: "{0}"; DestDir: "{{app}}{1}"; DestName: "{2}"; Flags: ignoreversion' -f $file.FullName,$dir,[IO.Path]::GetFileName($relative)
}
foreach ($required in 'WIMD.exe','Scintilla.dll','app.ico','render-tools\typst.exe','render-tools\mmdr.exe') {
    if (!$files.ContainsKey($required)) { throw "Missing $required" }
}
if ($lines.Count -ne 34) { throw 'Review changed portable package contents before packaging.' }
$utf = [Text.UTF8Encoding]::new($true)
[IO.File]::WriteAllLines($payload,[string[]]$lines,$utf)
# Never use a wildcard uninstall rule. A modified file or unknown version stays put.
$lines = foreach ($file in Get-ChildItem -File -Recurse -LiteralPath $legacy) {
    $relative = $file.FullName.Substring($legacy.Length + 1)
    if ($files.ContainsKey($relative) -or $relative -match "['{}\r\n]" -or
        $relative -notmatch '\.(dll|pdb|deps\.json|runtimeconfig\.json|woff2?|ttf|otf|js|css)$') { continue }
    "  RemoveLegacyFile('$relative', '$((Get-FileHash -LiteralPath $file.FullName).Hash)');"
}
[IO.File]::WriteAllLines($retired,[string[]]$lines,$utf)
& $Compiler '/Qp' "/DMyAppVersion=$version" "/DNativePayload=$payload" "/DLegacyManifest=$retired" "/O$dest" "$PSScriptRoot\..\packaging\WIMD.iss"
if ($LASTEXITCODE) { throw "ISCC returned $LASTEXITCODE" }
Get-FileHash -LiteralPath "$dest\WIMD-Setup-v$version-win-x64.exe"
