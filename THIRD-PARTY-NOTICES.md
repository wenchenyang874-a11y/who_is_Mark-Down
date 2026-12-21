# Third-party notices

The Windows installer includes Scintilla (Scintilla-LICENSE.txt), Microsoft Fluent UI System Icons (Fluent-Icons-LICENSE), Typst (render-tools/typst-LICENSE and typst-NOTICE), Mermaid Rust (render-tools/mmdr-LICENSE), and the MiTeX package under render-tools/packages. See the [build guide](rust-native/README.md#构建和验证) for pinned upstream sources and [Cargo.lock](rust-native/Cargo.lock) for Rust dependency versions.

## Bundled fonts

WIMD distributes unmodified LXGW WenKai Regular and LXGW WenKai Mono Regular (v1.530), LXGW Marker Gothic Regular (v1.004), JetBrains Mono Regular (v2.304), and Fira Code Regular (6.2), each under the **SIL Open Font License 1.1** rather than WIMD's Apache-2.0 license. Copyright holders include LXGW and The Klee Project Authors, The LXGW Marker Gothic Project Authors, The JetBrains Mono Project Authors, and The Fira Code Project Authors. The Marker Gothic authors list is also included unchanged as AUTHORS.txt.

The complete original licenses accompany each font in `fonts/<family>/OFL.txt` in the application directory (`assets/fonts/<family>/OFL.txt` in source). `fonts/README.md` includes fixed official sources, copyright statements, versions, file sizes and SHA-256 hashes.
