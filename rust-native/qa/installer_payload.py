"""Compile the shipping file list and retirement procedure in a disposable Inno harness.

No WIMD registry keys, application shutdown, uninstaller or launch commands are included.
"""
import ctypes
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys


def exercise(compiler, setup, legacy, out):
    out.mkdir()
    dest = out / "模拟安装目录"
    dest.mkdir()
    old = "Accessibility.dll"
    shutil.copyfile(legacy / old, dest / old)
    changed = dest / "AngleSharp.dll"
    changed.write_bytes(b"locally modified")
    user = dest / "private.md"
    user.write_bytes(b"preserve")
    marker = dest / "unknown.dll"
    marker.write_bytes(b"preserve")
    shipping = (Path(__file__).resolve().parents[2] / "packaging/WIMD.iss").read_text(encoding="utf-8-sig")
    assert 'AppId={{A278F55A-4D41-46B4-A1D9-DA41D8C7D655}' in shipping
    assert ' --workspace ""%1""' in shipping
    shortcuts = shipping.split("[Icons]", 1)[1].split("[Run]", 1)[0]
    for folder in ("autoprograms", "autodesktop"):
        entry = next(line for line in shortcuts.splitlines() if "{" + folder + "}" in line)
        assert r'IconFilename: "{app}\app.ico"; IconIndex: 0' in entry
    functions = shipping.split("function NativeAttributes", 1)[1].split("procedure CurStepChanged", 1)[0]
    assert "[Registry]" not in functions and "[Run]" not in functions
    script = out / "isolated.iss"
    script.write_text(f"""
#define LegacyManifest "{setup / 'retired.iss'}"
[Setup]
AppName=WIMD payload QA
AppId=WimdPayloadIsolatedQA
AppVersion=2.0.1
OutputDir={out}
OutputBaseFilename=isolated
DefaultDirName={dest}
PrivilegesRequired=lowest
UsePreviousAppDir=no
Uninstallable=no
CreateUninstallRegKey=no
CloseApplications=no
RestartApplications=no
Compression=none
[Files]
#include "{setup / 'payload.iss'}"
[Code]
const ExistingInstallFound=True;
      ExistingInstallVersion='1.9.5';
function NativeAttributes{functions}
procedure CurStepChanged(CurStep:TSetupStep);
begin
  if CurStep = ssPostInstall then RemoveVerifiedLegacyFiles;
end;
""", encoding="utf-8-sig")
    subprocess.run([compiler, "/Q", script], check=True, timeout=120)
    subprocess.run([out / "isolated.exe", "/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES",
                    f"/LOG={out / 'install.log'}"], check=True, timeout=120)
    assert not (dest / old).exists()
    assert changed.read_bytes() == b"locally modified"
    assert user.read_bytes() == marker.read_bytes() == b"preserve"
    assert (dest / "Scintilla-LICENSE.txt").is_file()
    assert not list(dest.glob("unins*.exe"))
    exe = dest / "WIMD.exe"
    # Search and file associations must work without starting WIMD.
    extract = ctypes.windll.shell32.ExtractIconExW
    for source in (exe, dest / "app.ico"):
        assert extract(str(source), -1, None, None, 0) == 1
        for size in (16, 32, 48, 256):
            icon = ctypes.c_void_p()
            assert ctypes.windll.shell32.SHDefExtractIconW(
                str(source), 0, 0, ctypes.byref(icon), None, size
            ) == 0 and icon.value
            ctypes.windll.user32.DestroyIcon(icon)

    assert hashlib.sha256(exe.read_bytes()).digest() == hashlib.sha256(
        (setup.parent / "candidate/wimd-native-probe.exe").read_bytes()).digest()
    print("PASS installed payload, removed original DLL, retained modified DLL and unknown files")


if __name__ == "__main__":
    exercise(*[Path(p).resolve() for p in sys.argv[1:]])
