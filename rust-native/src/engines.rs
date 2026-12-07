use std::{
    ffi::OsStr,
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use crate::document::Failure;

pub const MATH_IMPORT: &str = "#import \"@local/mitex:0.2.7\": mimath\n";

pub struct Engines {
    directory: PathBuf,
}

impl Engines {
    pub fn adjacent() -> Result<Self, Failure> {
        let mut path =
            std::env::current_exe().map_err(|error| Failure::at("render_executable", error))?;
        path.set_file_name("render-tools");
        Ok(Self { directory: path })
    }

    pub fn math(&self, scratch: &Path, latex: &str, display: bool) -> Result<PathBuf, Failure> {
        if !supported_math(latex) {
            return Err(invalid("math_input"));
        }
        let input = scratch.join("math.typ");
        let output = scratch.join("math.svg");
        let expression = literal(&crate::math_spacing::normalize(latex));
        let points = if display { 19 } else { 14 };
        fs::write(&input, format!("{MATH_IMPORT}#set page(width: auto, height: auto, margin: 1pt, fill: none)\n#set text(size: {points}pt)\n#mimath({expression}, block: {display})\n"))
            .map_err(|error| Failure::at("math_input", error))?;
        let mut command = self.typst_command(scratch);
        // Typst includes its default math and Latin fonts. Non-ASCII input
        // may need system fallback fonts, for example for text inside LaTeX.
        if latex.is_ascii() {
            command.arg("--ignore-system-fonts");
        }
        command.arg(input).arg(&output);
        run(
            command,
            scratch,
            Duration::from_secs(6),
            "math_typeset",
            None,
        )?;
        Ok(output)
    }

    pub fn mermaid(&self, scratch: &Path, text: &str) -> Result<PathBuf, Failure> {
        if text.len() > 128 * 1024 {
            return Err(invalid("diagram_input"));
        }
        let input = scratch.join("diagram.mmd");
        let output = scratch.join("diagram.svg");
        fs::write(&input, text).map_err(|error| Failure::at("diagram_input", error))?;
        let mut command = Command::new(self.directory.join("mmdr.exe"));
        command.arg("-i").arg(input).arg("-o").arg(&output);
        run(
            command,
            scratch,
            Duration::from_secs(6),
            "diagram_typeset",
            None,
        )?;
        Ok(output)
    }

    pub fn typst(
        &self,
        scratch: &Path,
        input: &Path,
        output: &Path,
        timeout: Duration,
        stage: &'static str,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), Failure> {
        let mut command = self.typst_command(scratch);
        command.arg(input).arg(output);
        run(command, scratch, timeout, stage, cancel)
    }

    fn typst_command(&self, scratch: &Path) -> Command {
        let mut command = Command::new(self.directory.join("typst.exe"));
        command
            .arg("compile")
            .arg("--root")
            .arg(scratch)
            .arg("--package-path")
            .arg(self.directory.join("packages"))
            .arg("--package-cache-path")
            .arg(scratch.join("packages"))
            .args([OsStr::new("--jobs"), OsStr::new("2")]);
        command
    }
}

pub fn supported_math(source: &str) -> bool {
    source.len() <= 16 * 1024 && !source.contains("\\iftypst")
}

/// Encode data in a Typst string even when Markdown contains code or directives.
pub fn literal(text: &str) -> String {
    use std::fmt::Write;
    let mut value = String::with_capacity(text.len() + 2);
    value.push('"');
    for c in text.chars() {
        match c {
            '"' => value.push_str("\\\""),
            '\\' => value.push_str("\\\\"),
            '\n' => value.push_str("\\n"),
            '\r' => value.push_str("\\r"),
            '\t' => value.push_str("\\t"),
            c if c.is_control() => write!(value, "\\u{{{:x}}}", c as u32).unwrap(),
            c => value.push(c),
        }
    }
    value.push('"');
    value
}

fn invalid(stage: &'static str) -> Failure {
    Failure::at(stage, io::ErrorKind::InvalidData.into())
}

fn run(
    mut command: Command,
    scratch: &Path,
    timeout: Duration,
    stage: &'static str,
    cancel: Option<&AtomicBool>,
) -> Result<(), Failure> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = command
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| Failure::at(stage, error))?;
    let start = Instant::now();
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::at(
                "pdf_cancelled",
                io::ErrorKind::Interrupted.into(),
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(invalid(stage)),
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(20)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::at(
                    stage,
                    result
                        .err()
                        .unwrap_or_else(|| io::ErrorKind::TimedOut.into()),
                ));
            }
        }
    }
}
