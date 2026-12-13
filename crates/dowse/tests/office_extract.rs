//! Office 文档（docx/xlsx/pptx）抽取的集成测试：程序化构造最小合法文件，
//! 走 rebuild_index 全链路，断言埋入的哨兵词可搜到；损坏文件单独一个用例，
//! 断言被跳过而不是把整条索引流水线带崩。

use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use dowse::{Searcher, rebuild_index};
use zip::write::SimpleFileOptions;

/// 逃生舱开关，跟 `tests/common/mod.rs::force_slow_lane_for_tests` 同一份文档、
/// 同一套 `Once` 理由——这个文件没有 `mod common`（不需要它的 tempdir 收尾
/// 辅助），本地补一份最小实现，避免为了一个函数把整个 common 模块引进来。
static FORCE_SLOW_LANE_INIT: std::sync::Once = std::sync::Once::new();

fn force_slow_lane_for_tests() {
    FORCE_SLOW_LANE_INIT.call_once(|| {
        // Safety: 全进程只有这一处写这个环境变量，`Once` 保证只执行一次；
        // 调用方约定"用 rebuild_index 之前先调这个函数"，不存在并发读者。
        unsafe {
            std::env::set_var("DOWSE_FORCE_SLOW_LANE", "1");
        }
    });
}

/// 建索引用的目标目录名不能带 "." 前缀——walk_index_files 会整棵跳过隐藏目录，
/// 而 tempfile 默认给临时目录起 ".tmpXXXX" 这种名字。
fn target_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("dowse-office-")
        .tempdir()
        .unwrap()
}

fn write_zip(path: &Path, entries: &[(&str, &str)]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default();
    for (name, content) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn count_hits(index_dir: &Path, query: &str) -> usize {
    let searcher = Searcher::open(index_dir).unwrap();
    searcher.search(query, 50).unwrap().len()
}

#[test]
fn office_documents_are_indexed_and_searchable() -> Result<()> {
    force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    let document_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>季度对账哨兵词 docx</w:t></w:r></w:p></w:body>
</w:document>"#;
    write_zip(
        &target.path().join("report.docx"),
        &[("word/document.xml", document_xml)],
    );

    let shared_strings = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1">
  <si><t>季度对账哨兵词 xlsx</t></si>
</sst>"#;
    write_zip(
        &target.path().join("data.xlsx"),
        &[("xl/sharedStrings.xml", shared_strings)],
    );

    let slide1 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>季度对账哨兵词 pptx</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;
    write_zip(
        &target.path().join("slides.pptx"),
        &[("ppt/slides/slide1.xml", slide1)],
    );

    let stats = rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(stats.indexed, 3, "三个 Office 文件都应被索引");

    assert_eq!(
        count_hits(index_dir.path(), "季度对账哨兵词"),
        3,
        "中文哨兵词应三种格式都命中"
    );
    assert_eq!(
        count_hits(index_dir.path(), "不存在的词零零零"),
        0,
        "不存在的词不应命中"
    );

    Ok(())
}

#[test]
fn corrupted_docx_is_skipped_not_indexed() -> Result<()> {
    force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    fs::write(target.path().join("broken.docx"), b"not a real zip file")?;
    fs::write(
        target.path().join("good.md"),
        "正常文件应该照常入索引 alpha",
    )?;

    let stats = rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(
        stats.indexed, 1,
        "损坏的 docx 应被跳过，只有 good.md 入索引"
    );
    assert_eq!(stats.skipped, 1);

    assert_eq!(count_hits(index_dir.path(), "alpha"), 1);
    Ok(())
}

#[test]
fn dev_files_extensionless_and_ipynb_are_indexed_cleanly() -> Result<()> {
    force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    fs::write(
        target.path().join("Hero.svelte"),
        "<script>export let title = 'sveltecomponentmarker';</script>",
    )?;
    fs::write(
        target.path().join("Layout.astro"),
        "---\nconst tag = 'astropagemarker';\n---\n<slot />",
    )?;
    fs::write(
        target.path().join("Dockerfile"),
        "FROM debian:bookworm-slim\nLABEL marker=\"dockerfilebuildmarker\"",
    )?;
    fs::write(
        target.path().join("Makefile"),
        "check:\n\tcargo test # makefiletargetmarker",
    )?;
    fs::write(
        target.path().join(".env"),
        "SECRET_TOKEN= leakedenvsecretmarker",
    )?;

    let notebook = serde_json::json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {},
        "cells": [
            {
                "cell_type": "markdown",
                "metadata": {},
                "source": "Notebook 实验摘要 ipynbsourcemarker"
            },
            {
                "cell_type": "code",
                "metadata": {},
                "source": ["x = 42\n", "print('ipynbcodemarker')"],
                "outputs": [
                    {
                        "output_type": "display_data",
                        "data": { "image/png": "ipynboutputbase64noisemarker" }
                    }
                ]
            }
        ]
    });
    fs::write(
        target.path().join("experiment.ipynb"),
        serde_json::to_vec(&notebook)?,
    )?;

    let stats = rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(
        stats.indexed, 5,
        "svelte/astro/Dockerfile/Makefile/ipynb 共 5 个文件应入索引，.env 被跳过"
    );
    assert_eq!(stats.skipped, 1, ".env 应计入 skipped");

    let searcher = Searcher::open(index_dir.path())?;
    let code_group = dowse::ext_group_by_name(Some("code"));
    for token in [
        "sveltecomponentmarker",
        "astropagemarker",
        "ipynbsourcemarker",
        "ipynbcodemarker",
    ] {
        assert_eq!(
            searcher
                .search_advanced(token, 10, code_group, dowse::SortMode::Relevance)?
                .len(),
            1,
            "{token} 应在 code 分组下可搜到"
        );
    }
    assert_eq!(count_hits(index_dir.path(), "dockerfilebuildmarker"), 1);
    assert_eq!(count_hits(index_dir.path(), "makefiletargetmarker"), 1);
    assert_eq!(
        count_hits(index_dir.path(), "ipynboutputbase64noisemarker"),
        0,
        "ipynb outputs 数据不应进入全文索引"
    );
    assert_eq!(
        count_hits(index_dir.path(), "leakedenvsecretmarker"),
        0,
        ".env 密钥文件不应进入全文索引"
    );

    Ok(())
}
