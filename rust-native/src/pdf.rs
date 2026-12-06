use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use wimd_markdown::{BlockContent, BlockStyle, Document, Graphic, Layout, RichText, RowAlignment};

use crate::{
    diagnostics::Log,
    document::{self, Failure},
    engines::{Engines, literal},
    images::Loader,
    preview_actions::external_uri,
};

pub struct Export {
    pub target: PathBuf,
    pub source: Option<PathBuf>,
    pub snapshot: String,
}

pub struct Summary {
    pub missing_graphics: usize,
}

pub fn export(
    export: Export,
    cancel: &AtomicBool,
    stage: impl Fn(&'static str),
    log: &Log,
    operation: u64,
) -> Result<Summary, Failure> {
    let Export {
        target,
        source,
        snapshot,
    } = export;
    if !target
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        || source
            .as_ref()
            .zip(target.canonicalize().ok().as_ref())
            .is_some_and(|(a, b)| a == b)
    {
        return Err(Failure::at(
            "pdf_destination",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    stage("snapshot");
    let existing = document::read_existing(&target)?;
    cancelled(cancel)?;
    let scratch = tempfile::tempdir().map_err(|error| Failure::at("pdf_workspace", error))?;
    let loader = Loader::new(source.as_deref().and_then(Path::parent), scratch.path())?;
    let layout = Layout::from_document(&Document::parse(&snapshot));
    let mut writer = Writer {
        layout: &layout,
        scratch: scratch.path(),
        loader,
        cancel,
        assets: HashMap::new(),
        log,
        operation,
    };
    stage("resources");
    let markup = writer.document()?;
    let missing_graphics = writer.assets.values().filter(|path| path.is_none()).count();
    let input = scratch.path().join("document.typ");
    let output = scratch.path().join("document.pdf");
    fs::write(&input, markup).map_err(|error| Failure::at("pdf_markup", error))?;
    cancelled(cancel)?;
    stage("pagination");
    Engines::adjacent()?.typst(
        scratch.path(),
        &input,
        &output,
        Duration::from_secs(45),
        "pdf_typeset",
        Some(cancel),
    )?;
    cancelled(cancel)?;
    let file = File::open(output).map_err(|error| Failure::at("pdf_read", error))?;
    const MAX_PDF: u64 = 96 * 1024 * 1024;
    let mut data = Vec::new();
    file.take(MAX_PDF + 1)
        .read_to_end(&mut data)
        .map_err(|error| Failure::at("pdf_read", error))?;
    if data.len() as u64 > MAX_PDF || !data.starts_with(b"%PDF-") {
        return Err(Failure::at(
            "pdf_validate",
            io::ErrorKind::InvalidData.into(),
        ));
    }
    cancelled(cancel)?;
    document::replace(&target, &data, existing.as_deref(), stage)?;
    Ok(Summary { missing_graphics })
}

fn cancelled(cancel: &AtomicBool) -> Result<(), Failure> {
    if cancel.load(Ordering::Relaxed) {
        Err(Failure::at(
            "pdf_cancelled",
            io::ErrorKind::Interrupted.into(),
        ))
    } else {
        Ok(())
    }
}

struct Writer<'a> {
    layout: &'a Layout,
    scratch: &'a Path,
    loader: Loader<'a>,
    cancel: &'a AtomicBool,
    assets: HashMap<Graphic, Option<String>>,
    log: &'a Log,
    operation: u64,
}

impl Writer<'_> {
    fn document(&mut self) -> Result<String, Failure> {
        let mut output = String::from(concat!(
            "#set page(paper: \"a4\", margin: 20mm)\n",
            "#set text(font: (\"Microsoft YaHei\", \"Noto Sans CJK SC\", \"Libertinus Serif\"), lang: \"zh\", size: 10.5pt)\n",
            "#set par(leading: 0.7em)\n",
            "#show link: it => text(fill: rgb(\"1a52a6\"), underline(it))\n",
        ));
        let mut labels = HashSet::new();
        let mut rows = self.layout.blocks().iter().peekable();
        while let Some(block) = rows.next() {
            cancelled(self.cancel)?;
            if labels.insert(block.source.start_line) {
                writeln!(output, "#metadata(none) <wimd-{}>", block.source.start_line).unwrap();
            }
            let content = match &block.content {
                BlockContent::TableRow {
                    cells,
                    header,
                    align,
                } => {
                    let mut table = format!(
                        "#table(columns: ({}), inset: 6pt,",
                        "1fr,".repeat(cells.len().max(1))
                    );
                    let current = self.cells(cells, align)?;
                    if *header {
                        write!(table, "table.header({current}),").unwrap();
                    } else {
                        table.push_str(&current);
                    }
                    while let Some(next) = rows.peek() {
                        let BlockContent::TableRow {
                            header: false,
                            cells,
                            align,
                        } = &next.content
                        else {
                            break;
                        };
                        table.push_str(&self.cells(cells, align)?);
                        rows.next();
                    }
                    table.push(')');
                    table
                }
                BlockContent::Text(rich) => self.rich(rich)?,
                BlockContent::Details { summary, .. } => {
                    format!("#strong[{}]", self.rich(summary)?)
                }
                BlockContent::Task { text, checked, .. } => format!(
                    "#text({}){}",
                    literal(if *checked { "☑ " } else { "☐ " }),
                    self.rich(text)?
                ),
                BlockContent::Code { text, language, .. } => {
                    let lang = language
                        .as_deref()
                        .map_or_else(String::new, |lang| format!(", lang: {}", literal(lang)));
                    format!(
                        "#block(fill: rgb(\"e9eef6\"), width: 100%, inset: 8pt, breakable: true)[#raw({}, block: true{lang})]",
                        literal(text)
                    )
                }
                BlockContent::Graphic { fallback, graphic } => {
                    let fallback = if fallback.is_empty() {
                        "图片"
                    } else {
                        fallback
                    };
                    self.graphic(graphic, fallback, true)?
                }
                BlockContent::Rule => "#line(length: 100%, stroke: 0.6pt + luma(170))".to_owned(),
            };
            match block.style {
                BlockStyle::Heading(level) => {
                    writeln!(output, "#heading(level: {level})[{content}]\n").unwrap()
                }
                _ if block.indent > 0 => writeln!(
                    output,
                    "#pad(left: {}pt)[{content}]\n",
                    block.indent.min(8) * 10
                )
                .unwrap(),
                _ => writeln!(output, "{content}\n").unwrap(),
            }
        }
        Ok(output)
    }

    fn cells(&mut self, cells: &[RichText], align: &[RowAlignment]) -> Result<String, Failure> {
        let mut out = String::new();
        for (column, cell) in cells.iter().enumerate() {
            let alignment = match align.get(column) {
                Some(RowAlignment::Right) => "right",
                Some(RowAlignment::Center) => "center",
                _ => "left",
            };
            write!(out, "table.cell(align: {alignment})[{}],", self.rich(cell)?).unwrap();
        }
        Ok(out)
    }

    fn rich(&mut self, rich: &RichText) -> Result<String, Failure> {
        let mut edges = vec![0, rich.text.len()];
        for span in rich
            .runs
            .iter()
            .map(|run| &run.display)
            .chain(rich.links.iter().map(|link| &link.display))
            .chain(rich.graphics.iter().map(|graphic| &graphic.display))
        {
            edges.extend([span.start, span.end]);
        }
        edges.sort_unstable();
        edges.dedup();
        let mut output = String::new();
        for edge in edges.windows(2) {
            let [first, end] = [edge[0], edge[1]];
            let raw = &rich.text[first..end];
            let graphic = rich
                .graphics
                .get(
                    rich.graphics
                        .partition_point(|item| item.display.end <= first),
                )
                .filter(|item| item.display.start == first && item.display.end == end);
            let run = rich
                .runs
                .get(rich.runs.partition_point(|run| run.display.end <= first))
                .filter(|run| run.display.contains(&first));
            let mut text = if let Some(graphic) = graphic {
                self.graphic(&graphic.graphic, raw, false)?
            } else if run.is_some_and(|run| run.style.monospace) {
                format!("#raw({})", literal(raw))
            } else {
                raw.split('\n')
                    .map(|line| format!("#text({})", literal(line)))
                    .collect::<Vec<_>>()
                    .join("#linebreak()")
            };
            if let Some(run) = run {
                for (on, name) in [
                    (run.style.strong, "strong"),
                    (run.style.emphasis, "emph"),
                    (run.style.strikethrough, "strike"),
                ] {
                    if on {
                        text = format!("#{name}[{text}]");
                    }
                }
            }
            if let Some(link) = rich
                .links
                .get(rich.links.partition_point(|link| link.display.end <= first))
                .filter(|link| link.display.contains(&first))
            {
                let target = self
                    .layout
                    .line_for_fragment(&link.destination)
                    .map(|line| format!("label(\"wimd-{line}\")"))
                    .or_else(|| external_uri(&link.destination).map(literal));
                if let Some(target) = target {
                    text = format!("#link({target})[{text}]");
                }
            }
            output.push_str(&text);
        }
        Ok(output)
    }

    fn graphic(
        &mut self,
        graphic: &Graphic,
        fallback: &str,
        block: bool,
    ) -> Result<String, Failure> {
        cancelled(self.cancel)?;
        if !self.assets.contains_key(graphic) {
            let result = self.loader.resolve_for_export(graphic);
            if let Err(error) = &result {
                self.log.event(
                    "pdf_graphic_fallback",
                    serde_json::json!({"operation": self.operation, "phase": error.phase}),
                );
            }
            let image = match result.ok().and_then(|asset| asset.export_image()) {
                Some((extension, bytes)) => {
                    let name = format!("asset-{}.{}", self.assets.len(), extension);
                    fs::write(self.scratch.join(&name), bytes)
                        .map_err(|error| Failure::at("pdf_resource_write", error))?;
                    Some(name)
                }
                None => None,
            };
            self.assets.insert(graphic.clone(), image);
        }
        let Some(name) = &self.assets[graphic] else {
            return Ok(format!("#text({})", literal(fallback)));
        };
        let (name, alt) = (literal(name), literal(fallback));
        if block {
            Ok(format!("#image({name}, alt: {alt})"))
        } else {
            Ok(format!(
                "#box(baseline: 15%, image({name}, height: 1.25em, alt: {alt}))"
            ))
        }
    }
}
