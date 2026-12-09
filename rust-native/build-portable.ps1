[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $ScintillaArchive,

    [Parameter(Mandatory)]
    [string] $TypstArchive,

    [Parameter(Mandatory)]
    [string] $MermaidArchive,

    [Parameter(Mandatory)]
    [string] $MermaidLicense,

    [Parameter(Mandatory)]
    [string] $MiTeXArchive,

    [Parameter(Mandatory)]
    [string] $OutputDirectory
)

$ErrorActionPreference = 'Stop'

function Resolve-VerifiedFile([string] $Path, [string] $Hash) {
    $resolved = (Resolve-Path -LiteralPath $Path).Path
    if ((Get-FileHash -LiteralPath $resolved).Hash -ne $Hash) {
        throw "The checksum does not match the pinned file at $resolved"
    }
    return $resolved
}

function Expand-PinnedEntries([string] $Archive, [string] $Directory, [hashtable] $Entries) {
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        foreach ($name in $Entries.Keys) {
            $entry = $zip.GetEntry($name)
            if ($null -eq $entry) { throw "The archive is missing $name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $Directory $Entries[$name]))
        }
    } finally {
        $zip.Dispose()
    }
}

$scintilla = Resolve-VerifiedFile $ScintillaArchive '68DABC521837F548298D584831C81B0FA5CDDC7C21C2EF253F5B3CC56289A747'
$typst = Resolve-VerifiedFile $TypstArchive '19CE3551153C2FE7EE9FA2F95208310C8F4D3209FEDB699E0333FAF8913F6736'
$mermaid = Resolve-VerifiedFile $MermaidArchive '11DF20C6A2B22C6DAD95A8F0176C5530D4DC9DE36EF289653EE9FEA13027B14C'
$mermaidNotice = Resolve-VerifiedFile $MermaidLicense '57ED7943C34463678A150769D4A4F6C95D2A190FE2C1977F74BC883492C94B86'
$mitex = Resolve-VerifiedFile $MiTeXArchive '0159E214845E49CBDC332D9D572DA112DAE5AD248072E0A7680D38C8307C2E15'

$destination = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $destination) {
    throw 'Choose a new output directory for the portable build.'
}
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
# Resolve CARGO_TARGET_DIR before building, against this script's directory.
# Cargo resolves a relative value against its own working directory (this folder,
# after Push-Location), while GetFullPath resolves against the PowerShell process
# directory — wherever the caller happened to be. Assigning the absolute path back
# makes the build and the copy below agree on one directory.
$previousTarget = $env:CARGO_TARGET_DIR
if ($previousTarget) {
    $targetRoot = if ([IO.Path]::IsPathRooted($previousTarget)) {
        [IO.Path]::GetFullPath($previousTarget)
    } else {
        [IO.Path]::GetFullPath((Join-Path $PSScriptRoot $previousTarget))
    }
} else {
    $targetRoot = Join-Path $PSScriptRoot 'target'
}
$env:CARGO_TARGET_DIR = $targetRoot
Push-Location -LiteralPath $PSScriptRoot
try {
    cargo build --release --offline --locked
    if ($LASTEXITCODE -ne 0) {
        throw 'The native probe did not build.'
    }
    # Same directory the build just used; hard-coding .\target either fails once
    # the variable is set or, worse, quietly packages a stale executable left in
    # the repository.
    $built = Join-Path $targetRoot 'release/wimd-native-probe.exe'
    if (-not (Test-Path -LiteralPath $built)) {
        throw "The release build did not produce $built"
    }
    $newestSource = Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'src') -Recurse -File |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newestSource.LastWriteTime -gt (Get-Item -LiteralPath $built).LastWriteTime) {
        throw "The executable is older than $($newestSource.Name); the build did not refresh it."
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Path $destination | Out-Null
    Expand-PinnedEntries $scintilla $destination @{ 'wscite/Scintilla.dll' = 'Scintilla.dll'; 'wscite/License.txt' = 'License.txt' }
    $helpers = Join-Path $destination 'render-tools'
    $package = Join-Path $helpers 'packages/local/mitex/0.2.7'
    New-Item -ItemType Directory -Path $package -Force | Out-Null
    Expand-PinnedEntries $typst $helpers @{
        'typst-x86_64-pc-windows-msvc/typst.exe' = 'typst.exe'
        'typst-x86_64-pc-windows-msvc/LICENSE' = 'typst-LICENSE'
        'typst-x86_64-pc-windows-msvc/NOTICE' = 'typst-NOTICE'
    }
    Expand-PinnedEntries $mermaid $helpers @{ 'mmdr.exe' = 'mmdr.exe' }
    Copy-Item -LiteralPath $mermaidNotice -Destination (Join-Path $helpers 'mmdr-LICENSE')
    tar.exe -xf $mitex -C $package
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath (Join-Path $package 'typst.toml'))) {
        throw 'MiTeX package extraction failed.'
    }
    $null = Resolve-VerifiedFile (Join-Path $destination 'Scintilla.dll') '15E48BD363335C63BE69CC0709E5275E301E122F44AD18390F4D16047657DBC9'
    $null = Resolve-VerifiedFile (Join-Path $helpers 'typst.exe') '081217A463ADB006F8894B44227FE4B9C9E91FC85F5463D5948E8370DB9BB31E'
    $null = Resolve-VerifiedFile (Join-Path $helpers 'mmdr.exe') '4040E3828440E56B2B54FF5BDB2570FFF91AC1A60C4A49F25F713D9CDDFC2CE9'
    $fontSource = Join-Path $PSScriptRoot '../assets/fonts'
    $fontTarget = Join-Path $destination 'fonts'
    New-Item -ItemType Directory -Path $fontTarget | Out-Null
    $fontFiles = @{
        'lxgw-wenkai/LXGWWenKai-Regular.ttf' = '2D73EEA94AD808999D90C0000C239A84A33B09D4BC6AB6C5B8BBF1EDA8A7FC8B'
        'lxgw-wenkai-mono/LXGWWenKaiMono-Regular.ttf' = '895CE1D2FA00D5CA3BEC0329D38E3190454F4B5FA7B4733F491C419FAF9753A1'
        'lxgw-marker-gothic/LXGWMarkerGothic-Regular.ttf' = 'CFC0FACBC1084735596425F91650C0FFEF2130F0853556476BDD9F59E164D382'
        'jetbrains-mono/JetBrainsMono-Regular.ttf' = 'A0BF60EF0F83C5ED4D7A75D45838548B1F6873372DFAC88F71804491898D138F'
        'fira-code/FiraCode-Regular.ttf' = '5992AB9640E2DF491B2F609467B1DE60E8BC39B2C28DB184342A0592D98F6117'
    }
    foreach ($relative in $fontFiles.Keys) {
        $verified = Resolve-VerifiedFile (Join-Path $fontSource $relative) $fontFiles[$relative]
        $parent = Split-Path $relative -Parent
        $target = Join-Path $fontTarget $parent
        New-Item -ItemType Directory -Path $target | Out-Null
        Copy-Item -LiteralPath $verified -Destination $target
        Copy-Item -LiteralPath (Join-Path $fontSource "$parent/OFL.txt") -Destination $target
    }
    Copy-Item -LiteralPath (Join-Path $fontSource 'lxgw-marker-gothic/AUTHORS.txt') -Destination (Join-Path $fontTarget 'lxgw-marker-gothic')
    Copy-Item -LiteralPath (Join-Path $fontSource 'README.md') -Destination $fontTarget
    # The Fluent SVG assets are compiled into the executable, so their MIT
    # notice has to travel with the package even though no .svg ships here.
    $iconLicense = Resolve-VerifiedFile (Join-Path $PSScriptRoot 'assets/icons/LICENSE') '69BC45DC42B9ACB96A69823ADBC6AE538374E3C0BDE169B855B32C48EAAEF52F'
    Copy-Item -LiteralPath $iconLicense -Destination (Join-Path $destination 'Fluent-Icons-LICENSE')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'assets/icons/README.md') -Destination (Join-Path $destination 'Fluent-Icons-README.md')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../assets/app.ico') -Destination $destination
    Copy-Item -LiteralPath $built -Destination $destination
    Write-Output $destination
} finally {
    Pop-Location
    # Leave the caller's environment as we found it.
    if ([string]::IsNullOrEmpty($previousTarget)) {
        Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    } else {
        $env:CARGO_TARGET_DIR = $previousTarget
    }
}
