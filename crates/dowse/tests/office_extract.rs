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

#[test]
fn secret_firewall_cannot_be_overridden_by_extra_text_exts_and_indexes_safe_files() -> Result<()> {
    force_slow_lane_for_tests();

    let index_dir_parent = tempfile::tempdir()?;
    let index_dir = index_dir_parent.path().join("index");
    let target = target_dir();

    // 即使用户在 rules.json 里显式追加了 pem / key / env / tfstate / npmrc 等敏感后缀，
    // 硬性凭据防火墙也必须无条件拦截，绝不允许任何密钥进入 Tantivy 索引。
    let rules = dowse::IndexRules {
        extra_text_exts: vec![
            "pem".into(),
            "key".into(),
            "env".into(),
            "tfstate".into(),
            "npmrc".into(),
        ],
        ..Default::default()
    };
    dowse::save_rules(&index_dir, &rules)?;

    // 应被硬性拦截的敏感凭据、私钥与目录文件：
    let ssh_dir = target.path().join(".ssh");
    fs::create_dir_all(&ssh_dir)?;
    let priv_cred_dir = target.path().join("private-credentials");
    fs::create_dir_all(&priv_cred_dir)?;

    let blocked_files: &[(&str, &str)] = &[
        (".env", "API_KEY=blockedsecretdotenvroot"),
        (".env.local", "TOKEN=blockedsecretdotenvlocal"),
        (".env.production", "DB_PASS=blockedsecretdotenvprod"),
        (
            ".ssh/id_rsa",
            "-----BEGIN OPENSSH PRIVATE KEY----- blockedsecretsshkey",
        ),
        (
            "cert.pem",
            "-----BEGIN CERTIFICATE----- blockedsecretcertpem",
        ),
        (
            "server.key",
            "-----BEGIN PRIVATE KEY----- blockedsecretserverkey",
        ),
        (
            ".npmrc",
            "//registry.npmjs.org/:_authToken=blockedsecretnpmrc",
        ),
        (
            "terraform.tfstate",
            r#"{"outputs":{"db_password":"blockedsecrettfstate"}}"#,
        ),
        (
            "client_secret_123.json",
            r#"{"installed":{"client_secret":"blockedsecretclientjson"}}"#,
        ),
        (
            "private-credentials/prod.json",
            r#"{"password":"blockedsecretprivcreddir"}"#,
        ),
    ];
    for (rel, body) in blocked_files {
        fs::write(target.path().join(rel), body)?;
    }

    // 必须正常收录且零误伤的公开模板与项目代码文件：
    let allowed_files: &[(&str, &str)] = &[
        (".env.example", "PUBLIC_API_URL=allowedenvexamplemarker"),
        (
            "keyboard.rs",
            "pub fn poll_keys() { /* allowedkeyboardrsmarker */ }",
        ),
        (
            "secret_guard.rs",
            "pub fn check_path() { /* allowedsecretguardrsmarker */ }",
        ),
        (
            "credentials_dialog.svelte",
            "<form>allowedcredentialssveltemarker</form>",
        ),
    ];
    for (rel, body) in allowed_files {
        fs::write(target.path().join(rel), body)?;
    }

    let stats = rebuild_index(&index_dir, target.path())?;
    assert_eq!(
        stats.indexed,
        allowed_files.len(),
        "仅 .env.example / keyboard.rs / secret_guard.rs / credentials_dialog.svelte 4 个安全文件应入索引"
    );

    for blocked_marker in [
        "blockedsecretdotenvroot",
        "blockedsecretdotenvlocal",
        "blockedsecretdotenvprod",
        "blockedsecretsshkey",
        "blockedsecretcertpem",
        "blockedsecretserverkey",
        "blockedsecretnpmrc",
        "blockedsecrettfstate",
        "blockedsecretclientjson",
        "blockedsecretprivcreddir",
    ] {
        assert_eq!(
            count_hits(&index_dir, blocked_marker),
            0,
            "敏感凭据哨兵词绝不能进入索引: {blocked_marker}"
        );
    }

    for allowed_marker in [
        "allowedenvexamplemarker",
        "allowedkeyboardrsmarker",
        "allowedsecretguardrsmarker",
        "allowedcredentialssveltemarker",
    ] {
        assert_eq!(
            count_hits(&index_dir, allowed_marker),
            1,
            "安全文件哨兵词应正常可搜: {allowed_marker}"
        );
    }

    // 再验证直接向 IndexUpdater 投递敏感文件的增量 Upsert 事件（例如直接监听到 .ssh/id_rsa 修改）同样被拦。
    let mut updater = dowse::IndexUpdater::open(&index_dir)?;
    let outcome = updater.apply(&[
        dowse::PendingChange {
            path: ssh_dir.join("id_rsa"),
            op: dowse::PendingOp::Upsert,
        },
        dowse::PendingChange {
            path: target.path().join("server.key"),
            op: dowse::PendingOp::Upsert,
        },
    ])?;
    assert_eq!(outcome.upserted, 0);
    assert_eq!(outcome.skipped, 2);
    drop(updater);
    assert_eq!(count_hits(&index_dir, "blockedsecretsshkey"), 0);
    assert_eq!(count_hits(&index_dir, "blockedsecretserverkey"), 0);

    Ok(())
}

#[test]
fn xlsx_multi_column_cells_numeric_values_and_single_pass_pdf_are_searchable() -> Result<()> {
    force_slow_lane_for_tests();

    let index_dir = tempfile::tempdir()?;
    let target = target_dir();

    // 1) 3 列以上 .xlsx：验证 sharedStrings.xml 相邻 <si> 独立分词不粘连，且 sheet 内数值 <v>、
    //    t="str" 公式字符串与 CDATA 内联字符串均可独立命中。
    let shared_strings = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="3" uniqueCount="3">
  <si><t>order_id</t></si>
  <si><t>alice</t></si>
  <si><t>INV2026</t></si>
</sst>"#;
    let sheet1 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="s"><v>1</v></c>
      <c r="C1" t="s"><v>2</v></c>
    </row>
    <row r="2">
      <c r="A2"><v>2026041588</v></c>
      <c r="B2" t="str"><f>UPPER("formulacachetoken")</f><v>FORMULACACHETOKEN</v></c>
      <c r="C2" t="inlineStr"><is><t><![CDATA[cdatainlinetoken]]></t></is></c>
      <c r="D2" t="e"><v>#N/A</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    write_zip(
        &target.path().join("ledger.xlsx"),
        &[
            ("xl/sharedStrings.xml", shared_strings),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 2) 多页合法文本 PDF：验证单趟 PagedPlainTextOutput 抽取后各页词条均入索引可搜。
    let s1 = b"BT /F1 16 Tf 72 700 Td (pdfpageonetoken) Tj ET";
    let s2 = b"BT /F1 16 Tf 72 700 Td (pdfpagetwotoken) Tj ET";
    let mut p1 = format!("<< /Length {} >>\nstream\n", s1.len()).into_bytes();
    p1.extend_from_slice(s1);
    p1.extend_from_slice(b"\nendstream");
    let mut p2 = format!("<< /Length {} >>\nstream\n", s2.len()).into_bytes();
    p2.extend_from_slice(s2);
    p2.extend_from_slice(b"\nendstream");
    let objs: &[Vec<u8>] = &[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        p1,
        p2,
    ];
    let mut pdf_bytes = Vec::from(&b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n"[..]);
    let mut offsets = Vec::new();
    for (idx, body) in objs.iter().enumerate() {
        offsets.push(pdf_bytes.len());
        pdf_bytes.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        pdf_bytes.extend_from_slice(body);
        pdf_bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = pdf_bytes.len();
    pdf_bytes
        .extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        pdf_bytes.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf_bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    fs::write(target.path().join("handbook.pdf"), pdf_bytes)?;

    let stats = rebuild_index(index_dir.path(), target.path())?;
    assert_eq!(stats.indexed, 2);

    for token in [
        "order_id",
        "alice",
        "INV2026",
        "2026041588",
        "FORMULACACHETOKEN",
        "cdatainlinetoken",
        "pdfpageonetoken",
        "pdfpagetwotoken",
    ] {
        assert_eq!(
            count_hits(index_dir.path(), token),
            1,
            "词条 {token} 必须独立分词并精准命中 1 篇文档"
        );
    }

    Ok(())
}
