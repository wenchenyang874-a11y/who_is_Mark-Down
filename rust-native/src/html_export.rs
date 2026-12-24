use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use pulldown_cmark::{Event, Options, Parser, Tag, html};

const HEAD: &str = r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>WIMD · Markdown</title><style>
body{font:17px/1.8 system-ui,sans-serif;color:#302930;max-width:52rem;margin:auto;padding:4vw;overflow-wrap:anywhere}
h1,h2{line-height:1.35;border-bottom:1px solid #e7dce3;padding-bottom:.4em}h2{margin-top:1.8em}
a{color:#984068}img{max-width:100%;height:auto}blockquote{margin-left:0;padding-left:1em;border-left:4px solid #b57391;color:#72586a}
pre,code,th{background:#f8f2f5}pre{overflow:auto;padding:1em;border-radius:10px}code{padding:.12em .3em}
table{border-collapse:collapse;display:block;overflow:auto}td,th{padding:.45em .9em;border:1px solid #dccbd4}
</style></head><body>"#;

pub fn start() {
    let Some(host) = App::host() else { return };
    if APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.html_exporting)) {
        app::status("正在导出 HTML，请稍候。");
        return;
    }
    let target = match dialog::file(host, true, dialog::FileKind::Html) {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(_) => {
            app::status("无法打开 HTML 导出对话框。");
            return;
        }
    };
    if !target
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("html") || v.eq_ignore_ascii_case("htm"))
    {
        app::status("请使用 .html 或 .htm 扩展名。");
        return;
    }
    let Some((ed, path)) = APP.with_borrow_mut(|s| {
        let a = s.as_mut().filter(|a| a.can_search() && !a.html_exporting)?;
        a.html_exporting = true;
        Some((a.window.editor, a.saved.as_ref().map(|v| v.path.clone())))
    }) else {
        return;
    };
    let snapshot = app::source_snapshot(ed);
    app::status("正在导出 HTML…");
    background(move || {
        Reply::Export((|| {
            if path
                .as_ref()
                .is_some_and(|p| navigation::same_recent(p, &target))
            {
                return Err("不能覆盖当前文档。".into());
            }
            let before = document::read_existing(&target).map_err(|_| "无法读取目标文件。")?;
            let loader = images::Loader::new(
                path.as_deref().and_then(|p| p.parent()),
                std::path::Path::new("."),
            )
            .ok();
            let (page, missing) = render(&snapshot, |url| loader.as_ref()?.offline_png(url))?;
            document::replace(&target, page.as_bytes(), before.as_deref(), |_| {})
                .map_err(|e| format!("HTML 导出失败（{}）{}", e.phase, e.error))?;
            Ok(missing)
        })())
    })
}

fn render(
    text: &str,
    mut image: impl FnMut(&str) -> Option<Vec<u8>>,
) -> std::result::Result<(String, usize), String> {
    let mut page = HEAD.to_owned();
    let mut missing = 0;
    let mut budget = 48 * 1024 * 1024usize;
    let events = Parser::new_ext(
        text,
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
    .map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let src = if let Some(bytes) = image(&dest_url).filter(|b| b.len() <= budget) {
                budget -= bytes.len();
                format!("data:image/png;base64,{}", STANDARD.encode(bytes))
            } else {
                missing += 1;
                String::new()
            };
            Event::Start(Tag::Image {
                link_type,
                dest_url: src.into(),
                title,
                id,
            })
        }
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let safe = dest_url.starts_with('#')
                || url::Url::parse(&dest_url)
                    .is_ok_and(|u| matches!(u.scheme(), "https" | "http" | "mailto"));
            Event::Start(Tag::Link {
                link_type,
                dest_url: if safe { dest_url } else { "#".into() },
                title,
                id,
            })
        }
        other => other,
    });
    html::push_html(&mut page, events);
    page.push_str("</body></html>");
    Ok((page, missing))
}

#[cfg(test)]
mod tests {
    #[test]
    fn inert_markup_offline_images_and_tables() {
        let (out,n)=super::render("# 文档\n\n<script>alert(1)</script>\n\n[x](javascript:alert) ![alt](x.png)\n\n|a|\n|---|\n|b|", |_|Some(vec![1,2])).unwrap();
        assert_eq!(n, 0);
        assert!(out.contains("<table>") && out.contains("data:image/png;base64,AQI="));
        assert!(!out.contains("<script>") && !out.contains("javascript:"));
    }
}
