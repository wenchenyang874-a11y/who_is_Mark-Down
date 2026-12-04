[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $ScintillaArchive,

    [Parameter(Mandatory)]
    [string] $OutputDirectory
)

$ErrorActionPreference = 'Stop'
$archive = (Resolve-Path -LiteralPath $ScintillaArchive).Path
$archiveHash = '68DABC521837F548298D584831C81B0FA5CDDC7C21C2EF253F5B3CC56289A747'
$dllHash = '15E48BD363335C63BE69CC0709E5275E301E122F44AD18390F4D16047657DBC9'
if ((Get-FileHash -LiteralPath $archive).Hash -ne $archiveHash) {
    throw 'The Scintilla 5.6.9 official SciTE archive does not match the checked archive.'
}

$destination = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $destination) {
    throw 'Choose a new output directory for the portable build.'
}
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Push-Location -LiteralPath $PSScriptRoot
try {
    cargo build --release --offline --locked
    if ($LASTEXITCODE -ne 0) {
        throw 'The native probe did not build.'
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        New-Item -ItemType Directory -Path $destination | Out-Null
        foreach ($name in @('Scintilla.dll', 'License.txt')) {
            $entry = $zip.GetEntry("wscite/$name")
            if ($null -eq $entry) { throw "The archive is missing $name." }
            $file = Join-Path $destination $name
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $file)
        }
        if ((Get-FileHash -LiteralPath (Join-Path $destination 'Scintilla.dll')).Hash -ne $dllHash) {
            throw 'The extracted Scintilla DLL does not match the checked DLL.'
        }
    } finally {
        $zip.Dispose()
    }
    Copy-Item -LiteralPath '.\target\release\wimd-native-probe.exe' -Destination $destination
    Write-Output $destination
} finally {
    Pop-Location
}
