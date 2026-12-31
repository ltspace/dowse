//! `dowse mcp` 的集成测试：真的起一个子进程跑编译好的 dowse 二进制，
//! 通过 stdio 走一遍 MCP 握手（initialize → tools/list → tools/call → prompts/list → prompts/get），
//! 用官方 rmcp client SDK 当测试客户端——这样握手细节（协议版本协商、
//! JSON-RPC 帧格式）交给 SDK 自己保证一致，不用我们手搓协议帧。
//!
//! 用 `DOWSE_INDEX_DIR` 环境变量把子进程指向一个 tempdir 索引，不碰
//! 用户机器上 `%LOCALAPPDATA%\dowse\index` 那份真索引。

use std::time::{Duration, SystemTime};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ContentBlock, GetPromptRequestParams};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use tokio::process::Command;

/// CI 默认测本次 cargo 构建的二进制；本机安装验收可用环境变量指向实际安装产物。
fn mcp_binary() -> std::ffi::OsString {
    std::env::var_os("DOWSE_MCP_BIN")
        .unwrap_or_else(|| std::ffi::OsString::from(env!("CARGO_BIN_EXE_dowse")))
}

/// 避免管理员环境下测试对临时目录反复触发全卷 C:\ $MFT 扫描（与 `office_extract.rs` 同口径）。
static FORCE_SLOW_LANE_INIT: std::sync::Once = std::sync::Once::new();

fn force_slow_lane_for_tests() {
    FORCE_SLOW_LANE_INIT.call_once(|| unsafe {
        std::env::set_var("DOWSE_FORCE_SLOW_LANE", "1");
    });
}

/// 建一个只有一篇文档的小索引，供子进程查询。
fn build_test_index() -> (tempfile::TempDir, tempfile::TempDir) {
    force_slow_lane_for_tests();
    let index_dir = tempfile::tempdir().expect("创建索引临时目录失败");
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-mcp-it-")
        .tempdir()
        .expect("创建被索引临时目录失败");

    std::fs::write(
        target_dir.path().join("note.md"),
        "系统采用分布式限流器保护后端服务。",
    )
    .expect("写测试文档失败");

    dowse::rebuild_index(index_dir.path(), target_dir.path()).expect("建索引失败");

    (index_dir, target_dir)
}

fn build_minimal_pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn pdf_stream_object(stream_body: &[u8]) -> Vec<u8> {
    let mut obj = format!("<< /Length {} >>\nstream\n", stream_body.len()).into_bytes();
    obj.extend_from_slice(stream_body);
    obj.extend_from_slice(b"\nendstream");
    obj
}

#[tokio::test]
async fn stdio_handshake_lists_tools_and_search_returns_structured_hit() {
    let (index_dir, _target_dir) = build_test_index();

    let index_dir_arg = index_dir.path().to_string_lossy().into_owned();

    let client = ()
        .serve(
            TokioChildProcess::new(Command::new(mcp_binary()).configure(|cmd| {
                cmd.arg("mcp").env("DOWSE_INDEX_DIR", &index_dir_arg);
            }))
            .expect("构造子进程 transport 失败"),
        )
        .await
        .expect("MCP initialize 握手失败");

    let server_info = client.peer_info();
    println!("[handshake] initialize 返回的 server info: {server_info:#?}");
    let implementation = server_info
        .as_ref()
        .and_then(|info| info.server_info.as_ref())
        .expect("initialize 应返回 serverInfo");
    assert_eq!(implementation.name, "dowse");
    assert_eq!(implementation.version, env!("CARGO_PKG_VERSION"));
    let capabilities = server_info
        .as_ref()
        .map(|info| &info.capabilities)
        .expect("initialize 应返回 capabilities");
    assert!(
        capabilities.tools.is_some() && capabilities.prompts.is_some(),
        "server capabilities 应同时启用 tools 与 prompts: {capabilities:#?}"
    );
    let instructions = server_info
        .as_ref()
        .and_then(|info| info.instructions.as_deref())
        .expect("initialize 应返回非空 instructions 引导 LLM 词法检索");
    assert!(!instructions.trim().is_empty());
    for expected_token in [
        "BM25",
        "multi_search",
        "recent_files",
        "preview",
        "char_offset",
        "read_file_chunk",
        "index_status",
        "path_prefix",
    ] {
        assert!(
            instructions.contains(expected_token),
            "instructions 应包含 {expected_token:?}: {instructions}"
        );
    }

    // tools/list：六个只读工具都应该在，且不应该有任何变更类工具。
    let tools = client
        .list_tools(Default::default())
        .await
        .expect("tools/list 失败");
    println!("[handshake] tools/list 返回: {tools:#?}");

    let names: Vec<String> = tools.tools.iter().map(|t| t.name.to_string()).collect();
    for expected in [
        "search",
        "multi_search",
        "recent_files",
        "preview",
        "read_file_chunk",
        "index_status",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "缺 {expected} 工具: {names:?}"
        );
    }
    assert_eq!(names.len(), 6, "工具清单应精准包含 6 个只读工具: {names:?}");
    assert!(
        tools.tools.iter().all(|tool| tool.output_schema.is_some()),
        "所有工具都应该声明 outputSchema: {:#?}",
        tools.tools
    );
    let search_tool = tools
        .tools
        .iter()
        .find(|tool| tool.name == "search")
        .unwrap();
    assert_eq!(
        search_tool.input_schema["properties"]["limit"]["minimum"],
        1
    );
    assert_eq!(
        search_tool.input_schema["properties"]["limit"]["maximum"],
        100
    );
    assert_eq!(
        search_tool.input_schema["properties"]["offset"]["maximum"],
        10000
    );
    assert!(
        search_tool.input_schema["properties"]["path_prefix"].is_object(),
        "search 工具 input_schema 应暴露 path_prefix 参数: {:#?}",
        search_tool.input_schema
    );
    let read_tool = tools
        .tools
        .iter()
        .find(|tool| tool.name == "read_file_chunk")
        .unwrap();
    assert_eq!(
        read_tool.input_schema["properties"]["max_chars"]["maximum"],
        8000
    );

    // tools/call search：真查一次，断言返回是结构化 JSON，snippet 带高亮标记。
    let result = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({"query": "限流器"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .expect("tools/call search 失败");
    println!("[handshake] tools/call search 返回: {result:#?}");

    assert_ne!(
        result.is_error,
        Some(true),
        "search 不应该报错: {result:#?}"
    );
    let structured = result
        .structured_content
        .expect("search 应该把结果放进 structured_content");
    let hits = structured["hits"].as_array().expect("hits 应该是数组");
    assert_eq!(hits.len(), 1, "应该命中刚建的那篇文档: {structured:#?}");
    assert!(
        hits[0]["path"].as_str().unwrap().ends_with("note.md"),
        "命中路径应该是 note.md: {structured:#?}"
    );
    assert!(
        hits[0]["snippet"].as_str().unwrap().contains('«'),
        "snippet 应该带 «» 高亮标记: {structured:#?}"
    );
    assert_eq!(structured["total_docs"], 1);

    let path = hits[0]["path"].as_str().unwrap().to_owned();
    let chunk = client
        .call_tool(
            CallToolRequestParams::new("read_file_chunk").with_arguments(
                serde_json::json!({"path": path, "max_chars": 5})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .expect("tools/call read_file_chunk 失败");
    assert_ne!(chunk.is_error, Some(true));
    assert_eq!(chunk.structured_content.unwrap()["returned_chars"], 5);

    client.cancel().await.expect("关闭 MCP client 失败");
}

#[tokio::test]
async fn tools_call_index_status_on_missing_index_returns_tool_level_error_with_build_hint() {
    let empty_dir = tempfile::tempdir().expect("创建空临时目录失败");

    let index_dir_arg = empty_dir.path().to_string_lossy().into_owned();

    let client = ()
        .serve(
            TokioChildProcess::new(Command::new(mcp_binary()).configure(|cmd| {
                cmd.arg("mcp").env("DOWSE_INDEX_DIR", &index_dir_arg);
            }))
            .expect("构造子进程 transport 失败"),
        )
        .await
        .expect("MCP initialize 握手失败");

    let result = client
        .call_tool(
            CallToolRequestParams::new("index_status")
                .with_arguments(serde_json::json!({}).as_object().unwrap().clone()),
        )
        .await
        .expect("tools/call 本身不应该失败——索引缺失是工具级错误，不是协议级错误");
    println!("[handshake] index_status 在缺索引时的返回: {result:#?}");

    assert_eq!(result.is_error, Some(true), "应该是工具级错误: {result:#?}");
    let structured = result.structured_content.expect("应该带结构化错误内容");
    let hint = structured["hint"].as_str().unwrap_or_default();
    assert!(
        hint.contains("dowse index"),
        "hint 字段应带建库指引: {structured:#?}"
    );

    client.cancel().await.expect("关闭 MCP client 失败");
}

#[tokio::test]
async fn stdio_search_path_prefix_isolates_sibling_dirs_and_paginates_accurately() {
    force_slow_lane_for_tests();
    let index_dir = tempfile::tempdir().expect("创建索引临时目录失败");
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-mcp-it-pfx-")
        .tempdir()
        .expect("创建被索引临时目录失败");

    let docs = target_dir.path().join("docs");
    let docs_sub = docs.join("sub");
    let docs_cn = target_dir.path().join("docs中文");
    let docs_archive = target_dir.path().join("docs_archive");
    for d in [&docs_sub, &docs_cn, &docs_archive] {
        std::fs::create_dir_all(d).expect("创建测试子目录失败");
    }
    std::fs::write(docs.join("first.md"), "报销规范 alpha_body_aaaaaaaa").unwrap();
    std::fs::write(docs_sub.join("2026财务报销规范.md"), "beta_body").unwrap();
    std::fs::write(docs_cn.join("leak_cn.md"), "报销规范 leak_cn").unwrap();
    std::fs::write(docs_archive.join("leak_arch.md"), "报销规范 leak_arch").unwrap();

    dowse::rebuild_index(index_dir.path(), target_dir.path()).expect("建索引失败");
    let index_dir_arg = index_dir.path().to_string_lossy().into_owned();

    let client = ()
        .serve(
            TokioChildProcess::new(Command::new(mcp_binary()).configure(|cmd| {
                cmd.arg("mcp").env("DOWSE_INDEX_DIR", &index_dir_arg);
            }))
            .expect("构造子进程 transport 失败"),
        )
        .await
        .expect("MCP initialize 握手失败");

    let prefix_arg = docs.to_string_lossy().replace('\\', "/");

    let page1 = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "报销规范",
                    "path_prefix": prefix_arg,
                    "limit": 1,
                    "offset": 0,
                    "sort": "size"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("第 1 页 search 调用失败");
    assert_ne!(page1.is_error, Some(true));
    let out1 = page1.structured_content.expect("应返回 structured_content");
    assert_eq!(out1["total_hits"], 2, "docs 内只应匹配 2 篇: {out1:#?}");
    assert_eq!(out1["total_docs"], 4);
    assert_eq!(out1["hits"].as_array().unwrap().len(), 1);
    assert!(
        out1["hits"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("first.md")
    );

    let page2 = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "报销规范",
                    "path_prefix": prefix_arg,
                    "limit": 1,
                    "offset": 1,
                    "sort": "size"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("第 2 页 search 调用失败");
    assert_ne!(page2.is_error, Some(true));
    let out2 = page2.structured_content.expect("应返回 structured_content");
    assert_eq!(out2["total_hits"], 2);
    assert_eq!(out2["hits"].as_array().unwrap().len(), 1);
    assert!(
        out2["hits"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("2026财务报销规范.md")
    );

    let py_res = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "2026 bxgf",
                    "path_prefix": docs.to_string_lossy()
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("拼音 search 调用失败");
    assert_ne!(py_res.is_error, Some(true));
    let py_out = py_res.structured_content.unwrap();
    assert_eq!(py_out["total_hits"], 1);
    assert!(
        py_out["hits"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("2026财务报销规范.md")
    );

    client.cancel().await.expect("关闭 MCP client 失败");
}

#[tokio::test]
async fn stdio_multi_search_rrf_preview_char_offset_recent_files_and_prompts_e2e() {
    force_slow_lane_for_tests();
    let index_dir = tempfile::tempdir().expect("创建索引临时目录失败");
    let target_dir = tempfile::Builder::new()
        .prefix("dowse-mcp-it-w2-")
        .tempdir()
        .expect("创建被索引临时目录失败");

    // 1) 构造 3 篇用于验证 RRF 多路同义词融合的文档，并显式设置不同 mtime 以测 recent_files 顺序
    let cn_only = target_dir.path().join("cn_draft.md");
    let en_only = target_dir.path().join("en_memo.md");
    let bilingual_winner = target_dir.path().join("reimbursement_policy.md");

    std::fs::write(&cn_only, "差旅报销 差旅报销 差旅报销 零散草稿记录。").unwrap();
    std::fs::write(
        &en_only,
        "reimbursement reimbursement reimbursement internal draft.",
    )
    .unwrap();
    std::fs::write(
        &bilingual_winner,
        "2026 年度差旅报销与住宿标准（Travel Reimbursement Policy）：一线城市上限 650 元。",
    )
    .unwrap();

    // 2) 构造跨两窗的长源码文件（验证 preview 的 line + char_offset -> read_file_chunk 精准直达）
    let mut rs_lines = vec![
        "// Module header".to_string(),
        "pub fn first_window_entry() { let tag = \"ANCHOR_BEACON\"; }".to_string(), // line 2
    ];
    while rs_lines.len() < 48 {
        rs_lines.push(format!(
            "// filler line {:03}: 中间常规状态流转日志与缓冲区计数 padding_filler_segment",
            rs_lines.len() + 1
        ));
    }
    rs_lines.push(
        "pub fn second_window_target() { println!(\"WINDOW_TWO_PAYLOAD ANCHOR_BEACON\"); }"
            .to_string(),
    ); // line 49
    let code_file = target_dir.path().join("engine.rs");
    std::fs::write(&code_file, rs_lines.join("\n")).unwrap();

    // 3) 构造真实双页 PDF 文件（验证 preview 的 page=1,2 + windows[1].char_offset -> read_file_chunk）
    let pdf_file = target_dir.path().join("handbook.pdf");
    let p1_stream = b"BT /F1 14 Tf 72 700 Td (PageOneHeader PDFANCHOR overview) Tj ET";
    let p2_stream = b"BT /F1 14 Tf 72 700 Td (PageTwoTargetSection PDFANCHOR details) Tj ET";
    let pdf_bytes = build_minimal_pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        pdf_stream_object(p1_stream),
        pdf_stream_object(p2_stream),
    ]);
    std::fs::write(&pdf_file, pdf_bytes).unwrap();

    // 设定严格递增的 mtime：cn_draft(最旧, 10天前) < en_memo(3天前) < code_file(2天前) < pdf_file(1天前) < bilingual_winner(最新, 10分钟前)
    let now = SystemTime::now();
    for (file, age) in [
        (&cn_only, Duration::from_secs(10 * 86_400)),
        (&en_only, Duration::from_secs(3 * 86_400)),
        (&code_file, Duration::from_secs(2 * 86_400)),
        (&pdf_file, Duration::from_secs(86_400)),
        (&bilingual_winner, Duration::from_secs(600)),
    ] {
        std::fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(now - age)
            .unwrap();
    }

    dowse::rebuild_index(index_dir.path(), target_dir.path()).expect("建索引失败");
    let index_dir_arg = index_dir.path().to_string_lossy().into_owned();

    let client = ()
        .serve(
            TokioChildProcess::new(Command::new(mcp_binary()).configure(|cmd| {
                cmd.arg("mcp").env("DOWSE_INDEX_DIR", &index_dir_arg);
            }))
            .expect("构造子进程 transport 失败"),
        )
        .await
        .expect("MCP initialize 握手失败");

    // ── A. multi_search RRF：同时命中双语同义词的文档排第 1，返回 matched_queries 与 per_query_totals ──
    let rrf_res = client
        .call_tool(
            CallToolRequestParams::new("multi_search").with_arguments(
                serde_json::json!({
                    "queries": ["差旅报销", "reimbursement"],
                    "ext": "md",
                    "limit": 10
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("tools/call multi_search 失败");
    assert_ne!(rrf_res.is_error, Some(true));
    let rrf_json = rrf_res.structured_content.expect("multi_search 结构化输出");
    assert_eq!(rrf_json["unique_candidates"], 3);
    assert_eq!(rrf_json["per_query_totals"].as_array().unwrap().len(), 2);
    let rrf_hits = rrf_json["hits"].as_array().unwrap();
    assert_eq!(rrf_hits.len(), 3);
    assert!(
        rrf_hits[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("reimbursement_policy.md"),
        "双语共指文档应被 RRF 推至第 1: {rrf_json:#?}"
    );
    assert_eq!(
        rrf_hits[0]["matched_queries"],
        serde_json::json!(["差旅报销", "reimbursement"])
    );
    assert!(
        rrf_hits[0]["rrf_score"].as_f64().unwrap() > rrf_hits[1]["rrf_score"].as_f64().unwrap()
    );

    // ── B. preview 多窗口（源码 line + char_offset -> read_file_chunk 直达第 2 窗） ──
    let code_search = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({ "query": "ANCHOR_BEACON" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap()
        .structured_content
        .unwrap();
    let indexed_code_path = code_search["hits"][0]["path"].as_str().unwrap().to_string();

    let code_preview = client
        .call_tool(
            CallToolRequestParams::new("preview").with_arguments(
                serde_json::json!({
                    "path": indexed_code_path,
                    "query": "ANCHOR_BEACON",
                    "max_windows": 8
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("源码 preview 调用失败")
        .structured_content
        .unwrap();
    let code_windows = code_preview["windows"].as_array().unwrap();
    assert_eq!(code_windows.len(), 2, "源码应拆分为 2 个不重叠预览窗口");
    assert_eq!(code_windows[0]["line"], 2);
    assert_eq!(code_windows[1]["line"], 49);
    let win2_offset = code_windows[1]["char_offset"].as_u64().unwrap();
    assert!(win2_offset > 0);
    let win2_clean_snippet = code_windows[1]["snippet"]
        .as_str()
        .unwrap()
        .replace(['«', '»'], "");

    let code_chunk = client
        .call_tool(
            CallToolRequestParams::new("read_file_chunk").with_arguments(
                serde_json::json!({
                    "path": indexed_code_path,
                    "offset_chars": win2_offset,
                    "max_chars": 400
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("按 windows[1].char_offset 读取源码分块失败")
        .structured_content
        .unwrap();
    let code_chunk_text = code_chunk["content"].as_str().unwrap();
    assert!(
        code_chunk_text.contains("WINDOW_TWO_PAYLOAD")
            && win2_clean_snippet
                .starts_with(&code_chunk_text.chars().take(40).collect::<String>()),
        "read_file_chunk(offset_chars=windows[1].char_offset) 应直达第 2 窗起点: chunk={code_chunk_text:?}, snippet={win2_clean_snippet:?}"
    );

    // ── C. preview 多窗口（双页 PDF page=1,2 + windows[1].char_offset -> read_file_chunk 直达第 2 页） ──
    let pdf_search = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({ "query": "PDFANCHOR" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .unwrap()
        .structured_content
        .unwrap();
    let indexed_pdf_path = pdf_search["hits"][0]["path"].as_str().unwrap().to_string();

    let pdf_preview = client
        .call_tool(
            CallToolRequestParams::new("preview").with_arguments(
                serde_json::json!({
                    "path": indexed_pdf_path,
                    "query": "PDFANCHOR"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("PDF preview 调用失败")
        .structured_content
        .unwrap();
    let pdf_windows = pdf_preview["windows"].as_array().unwrap();
    assert_eq!(pdf_windows.len(), 2, "双页 PDF 应按页生成 2 个窗口");
    assert_eq!(pdf_windows[0]["page"], 1);
    assert_eq!(pdf_windows[1]["page"], 2);
    let pdf_win2_offset = pdf_windows[1]["char_offset"].as_u64().unwrap();
    assert!(pdf_win2_offset > 0);

    let pdf_chunk = client
        .call_tool(
            CallToolRequestParams::new("read_file_chunk").with_arguments(
                serde_json::json!({
                    "path": indexed_pdf_path,
                    "offset_chars": pdf_win2_offset,
                    "max_chars": 200
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("按 windows[1].char_offset 读取 PDF 第 2 页失败")
        .structured_content
        .unwrap();
    let pdf_chunk_text = pdf_chunk["content"].as_str().unwrap();
    assert!(
        pdf_chunk_text.starts_with("PageTwoTargetSection"),
        "PDF windows[1].char_offset 应直接落在第 2 页正文开头，实际: {pdf_chunk_text:?}"
    );

    // ── D. recent_files 零关键词时间线：since="7d" + kind="text" + ext="md,pdf" ──
    // cn_draft.md 修改时间在 10 天前，应被 since="7d" 过滤掉；其余 3 篇 md/pdf 按最新在前排列并附带摘录
    let recent_res = client
        .call_tool(
            CallToolRequestParams::new("recent_files").with_arguments(
                serde_json::json!({
                    "since": "7d",
                    "kind": "text",
                    "ext": "md,pdf"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("tools/call recent_files 失败");
    assert_ne!(recent_res.is_error, Some(true));
    let recent_json = recent_res.structured_content.unwrap();
    assert_eq!(
        recent_json["total_hits"], 3,
        "7d 内 md/pdf 共 3 篇: {recent_json:#?}"
    );
    let recent_hits = recent_json["hits"].as_array().unwrap();
    assert!(
        recent_hits[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("reimbursement_policy.md")
    );
    assert!(
        recent_hits[1]["path"]
            .as_str()
            .unwrap()
            .ends_with("handbook.pdf")
    );
    assert!(
        recent_hits[2]["path"]
            .as_str()
            .unwrap()
            .ends_with("en_memo.md")
    );
    assert!(
        recent_hits
            .iter()
            .all(|h| !h["excerpt"].as_str().unwrap_or_default().is_empty()),
        "每条近期文件应带非空正文摘录: {recent_hits:#?}"
    );

    // ── E. prompts/list + prompts/get：3 个内置工作流 Prompt 全量握手验证 ──
    let prompts_list = client
        .list_prompts(Default::default())
        .await
        .expect("prompts/list 失败");
    let prompt_names: Vec<String> = prompts_list
        .prompts
        .iter()
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(
        prompt_names,
        vec![
            "deep-doc-research".to_string(),
            "inspect-latest-screenshot".to_string(),
            "weekly-work-digest".to_string(),
        ]
    );

    let p_shot = client
        .get_prompt(GetPromptRequestParams::new("inspect-latest-screenshot"))
        .await
        .expect("get_prompt inspect-latest-screenshot 失败");
    assert_eq!(p_shot.messages.len(), 1);
    match &p_shot.messages[0].content {
        ContentBlock::Text(t) => {
            assert!(t.text.contains("recent_files") && t.text.contains("kind: \"image\""));
        }
        other => panic!("预期文本 PromptMessage，实际: {other:?}"),
    }

    let p_digest = client
        .get_prompt(
            GetPromptRequestParams::new("weekly-work-digest").with_arguments(
                serde_json::json!({ "since": "14d" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await
        .expect("get_prompt weekly-work-digest 失败");
    match &p_digest.messages[0].content {
        ContentBlock::Text(t) => {
            assert!(t.text.contains("14d") && t.text.contains("recent_files"));
        }
        other => panic!("预期文本 PromptMessage，实际: {other:?}"),
    }

    let p_research = client
        .get_prompt(
            GetPromptRequestParams::new("deep-doc-research").with_arguments(
                serde_json::json!({
                    "topic": "差旅住宿报销标准",
                    "path_prefix": "D:/docs/finance"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("get_prompt deep-doc-research 失败");
    match &p_research.messages[0].content {
        ContentBlock::Text(t) => {
            assert!(
                t.text.contains("差旅住宿报销标准")
                    && t.text.contains("multi_search")
                    && t.text.contains("char_offset")
                    && t.text.contains("D:/docs/finance")
            );
        }
        other => panic!("预期文本 PromptMessage，实际: {other:?}"),
    }

    // ── F. search / multi_search 反向过滤（exclude_ext / exclude_path）与 first_page ──
    assert_eq!(
        pdf_search["hits"][0]["first_page"], 1,
        "PDF 命中结果应直接附带 first_page=1: {pdf_search:#?}"
    );
    let excl_res = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "reimbursement",
                    "exclude_ext": "md"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .expect("exclude_ext 调用失败");
    assert_ne!(excl_res.is_error, Some(true));
    let excl_json = excl_res.structured_content.unwrap();
    let excl_hits = excl_json["hits"].as_array().unwrap();
    assert!(
        excl_hits.iter().all(|h| h["kind"] != "md"),
        "exclude_ext=md 后不应返回 md 文档: {excl_hits:#?}"
    );

    client.cancel().await.expect("关闭 MCP client 失败");
}

#[tokio::test]
async fn wave5_cli_and_mcp_hardening_regressions_e2e() {
    force_slow_lane_for_tests();
    let storage_dir = tempfile::tempdir().expect("创建隔离存储临时目录失败");
    let index_dir = storage_dir.path().join("index");
    let root_a = tempfile::Builder::new()
        .prefix("dowse-w5-ra-")
        .tempdir()
        .expect("创建 root_a 失败");
    let root_b = tempfile::Builder::new()
        .prefix("dowse-w5-rb-")
        .tempdir()
        .expect("创建 root_b 失败");

    std::fs::write(root_a.path().join("alpha.rs"), "fn wave5_probe_token() {}").unwrap();
    std::fs::write(root_a.path().join("notes.md"), "wave5_probe_token markdown").unwrap();
    std::fs::write(root_b.path().join("orphan.md"), "wave5_probe_token orphan").unwrap();

    dowse::rebuild_index(&index_dir, root_a.path()).expect("建索引失败");
    {
        let mut updater = dowse::IndexUpdater::open(&index_dir).unwrap();
        dowse::index_root_incremental(&index_dir, root_b.path(), &mut updater).unwrap();
    }

    let index_dir_arg = index_dir.to_string_lossy().into_owned();

    // 1) CLI `dowse search <q> -n 0` 必须友好拦截且不 panic
    //    （提示语言跟随 DOWSE_LANG）
    for (lang, expected) in [
        ("zh", "limit (-n) 必须大于 0"),
        ("en", "limit (-n) must be greater than 0"),
        ("fr", "limit (-n) doit être supérieur à 0"),
    ] {
        let zero_out = Command::new(mcp_binary())
            .args(["search", "wave5_probe_token", "-n", "0"])
            .env("DOWSE_INDEX_DIR", &index_dir_arg)
            .env("DOWSE_LANG", lang)
            .output()
            .await
            .expect("执行 CLI search -n 0 失败");
        assert!(!zero_out.status.success());
        let zero_stderr = String::from_utf8_lossy(&zero_out.stderr);
        assert!(
            zero_stderr.contains(expected),
            "CLI -n 0 应报友好错误（{lang}），实际 stderr: {zero_stderr}"
        );
    }

    // 2) CLI `--ext .rs` 自动剥前导点精准命中
    let dot_ext_out = Command::new(mcp_binary())
        .args(["search", "wave5_probe_token", "--ext", ".rs"])
        .env("DOWSE_INDEX_DIR", &index_dir_arg)
        .output()
        .await
        .expect("执行 CLI search --ext .rs 失败");
    assert!(dot_ext_out.status.success());
    let dot_stdout = String::from_utf8_lossy(&dot_ext_out.stdout);
    assert!(
        dot_stdout.contains("alpha.rs") && !dot_stdout.contains("notes.md"),
        "CLI --ext .rs 应仅命中 alpha.rs: {dot_stdout}"
    );

    // 3) CLI 增量命令在写入锁被占用时返回准确互斥提示，绝不误导去跑 `dowse index`
    {
        let _held_lock = dowse::IndexUpdater::open(&index_dir).expect("父进程持锁失败");
        let lock_out = Command::new(mcp_binary())
            .args(["roots", "reconcile"])
            .env("DOWSE_INDEX_DIR", &index_dir_arg)
            .env("DOWSE_LANG", "zh")
            .output()
            .await
            .expect("执行 CLI roots reconcile 失败");
        assert!(!lock_out.status.success());
        let lock_stderr = String::from_utf8_lossy(&lock_out.stderr);
        assert!(
            lock_stderr.contains("索引写入锁正被后台常驻 dowse-app 或 dowse watch 占用"),
            "持锁冲突应给出准确互斥指引，实际 stderr: {lock_stderr}"
        );
        assert!(
            !lock_stderr.contains("dowse index"),
            "持锁冲突绝不能误导运行 dowse index，实际 stderr: {lock_stderr}"
        );
    }

    // 4) MCP stdio：模拟 remove_root 半途崩溃遗留 root_b 孤儿文档 + 验证 .ext、exclude_ext="."、4 字节非 ASCII 时区、超长 query
    let meta_path = storage_dir.path().join("index-meta.json");
    let mut meta_val: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    let canon_a = root_a.path().canonicalize().unwrap();
    meta_val["roots"] = serde_json::json!([canon_a]);
    std::fs::write(&meta_path, serde_json::to_vec(&meta_val).unwrap()).unwrap();

    let client = ()
        .serve(
            TokioChildProcess::new(Command::new(mcp_binary()).configure(|cmd| {
                cmd.arg("mcp")
                    .env("DOWSE_INDEX_DIR", &index_dir_arg)
                    .env("DOWSE_LANG", "fr");
            }))
            .expect("构造子进程 transport 失败"),
        )
        .await
        .expect("MCP initialize 握手失败");

    // 4a) ext: ".rs" 命中 alpha.rs；ext: [".md"] 仅命中已注册根的 notes.md 且 total_hits 扣减孤儿文档后为 1
    let rs_hit = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "wave5_probe_token",
                    "ext": ".rs"
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(rs_hit["total_hits"], 1);
    assert!(
        rs_hit["hits"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("alpha.rs")
    );

    let md_hit = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "wave5_probe_token",
                    "ext": [".md"]
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(
        md_hit["total_hits"], 1,
        "孤儿根文档被二次过滤后 total_hits 必须同步扣减为 1: {md_hit:#?}"
    );
    assert_eq!(md_hit["hits"].as_array().unwrap().len(), 1);
    assert!(
        md_hit["hits"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("notes.md")
    );

    // 4b) exclude_ext: "." 清洗为空后必须返回协议级 invalid_params 错误
    let bad_excl = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({
                    "query": "wave5_probe_token",
                    "exclude_ext": "."
                })
                .as_object()
                .unwrap()
                .clone(),
            ),
        )
        .await;
    assert!(bad_excl.is_err(), "exclude_ext=\".\" 应返回 invalid_params");

    // 4c) 4 字节非 ASCII 时区后缀（"+8时" 与 "+😀"）平滑返回 invalid_params，绝不导致 MCP 子进程 panic 断连
    for bad_tz in ["2026-03-15T10:00:00+8时", "2026-03-15T10:00:00+😀"] {
        let tz_res = client
            .call_tool(
                CallToolRequestParams::new("recent_files").with_arguments(
                    serde_json::json!({ "since": bad_tz })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await;
        assert!(
            tz_res.is_err(),
            "非法时区 {bad_tz:?} 应平滑返回 invalid_params"
        );
    }

    // 4d) 超出 4096 字节的 query 返回 invalid_params
    let long_q = "x".repeat(4097);
    let long_res = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({ "query": long_q })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await;
    assert!(long_res.is_err(), "超长 query 应返回 invalid_params");

    // 4d-2) 库内错误经 MCP 返回时语言固定，不随 DOWSE_LANG=fr 变化
    let bad_size = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(
                serde_json::json!({ "query": "size:abc" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .await;
    let bad_size = format!("{bad_size:?}");
    assert!(
        bad_size.contains("缺少比较符") && !bad_size.contains("comparaison"),
        "MCP 错误文案不应随用户界面语言变化: {bad_size}"
    );

    // 4e) 子进程存活无虞，后续 index_status 正常返回
    let st_res = client
        .call_tool(
            CallToolRequestParams::new("index_status")
                .with_arguments(serde_json::json!({}).as_object().unwrap().clone()),
        )
        .await
        .expect("经历异常输入后 MCP 进程应完好存活");
    assert_ne!(st_res.is_error, Some(true));

    client.cancel().await.expect("关闭 MCP client 失败");
}
