//! 硬编码敏感凭据与密钥路径防火墙（[`is_sensitive_path`]）。
//!
//! 许多开发者顾虑将通用 `filesystem` MCP 挂载到个人电脑，担心 AI Agent 意外读取
//! `.env`、`.ssh/id_rsa`、`.aws/credentials`、`.npmrc` 或私钥证书。Dowse 的 MCP 仅读取
//! Tantivy 本地索引快照；本模块在文本抽取、图片 OCR、建索引与启动对账四条入口前提供
//! **不可通过 `rules.json`（如 `extra_text_exts`）覆盖的硬性隔离墙**，确保私钥、令牌与
//! 本地密文库永远不会进入全文索引。

use std::path::Path;

/// 路径任意层级命中即整棵拦截的敏感目录名（全小写比对）。
const SENSITIVE_DIR_NAMES: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".solana",
    "private-credentials",
];

/// 允许作为公开配置模板正常收录进全文索引的 `.env.<suffix>` 安全后缀（全小写比对）。
const SAFE_DOTENV_TEMPLATE_SUFFIXES: &[&str] = &[
    "example", "sample", "template", "dist", "defaults", "schema",
];

/// 私钥、TLS/签名证书与密码保险库扩展名（不含前导点，全小写比对）。
const SENSITIVE_EXTS: &[&str] = &[
    "pem", "key", "pfx", "p12", "jks", "keystore", "kdbx", "ovpn", "age", "ppk",
];

/// 私钥、SSH 信任链、包管理器、云厂商、数据库与 IaC 状态等精确敏感文件名（全小写比对）。
const SENSITIVE_EXACT_FILENAMES: &[&str] = &[
    // SSH 私钥与主机/授权链
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "id_ecdsa_sk",
    "id_ed25519_sk",
    "authorized_keys",
    "known_hosts",
    // direnv 密钥脚本
    ".envrc",
    // 包管理器、云厂商、数据库凭据与 Terraform 状态文件
    ".npmrc",
    ".pypirc",
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".pgpass",
    ".my.cnf",
    ".s3cfg",
    "credentials.json",
    "gcloud-credentials.json",
    "terraform.tfstate",
    "terraform.tfstate.backup",
];

/// 剥除 Windows 扩展长度前缀（`\\?\UNC\`、`\\?\`、`//?/UNC/`、`//?/`）以及盘符前缀（`C:`），
/// 跨平台统一按 `/` 与 `\` 切出非空的常规路径片段（过滤 `.` 与 `..`，并剥除 Win32 隐式忽略的尾点与尾空格）。
fn normalized_segments(raw: &str) -> impl Iterator<Item = &str> {
    let stripped = strip_verbatim_and_drive(raw);
    stripped
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .map(|seg| seg.trim_end_matches(['.', ' ']))
        .filter(|seg| !seg.is_empty())
}

fn strip_verbatim_and_drive(raw: &str) -> &str {
    let after_verbatim = if let Some(rest) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
    {
        if rest.len() >= 4
            && rest.as_bytes()[..3].eq_ignore_ascii_case(b"unc")
            && matches!(rest.as_bytes()[3], b'\\' | b'/')
        {
            &rest[4..]
        } else {
            rest
        }
    } else {
        raw
    };

    let bytes = after_verbatim.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &after_verbatim[2..]
    } else {
        after_verbatim
    }
}

/// 判断该路径是否属于允许入索引的安全 `.env` 模板文件（如 `.env.example`、`.env.template`）。
pub(crate) fn is_safe_dotenv_template(path: &Path) -> bool {
    let lossy = path.to_string_lossy();
    let Some(file_name) = normalized_segments(&lossy).last() else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    let Some(suffix) = lower.strip_prefix(".env.") else {
        return false;
    };
    SAFE_DOTENV_TEMPLATE_SUFFIXES.contains(&suffix)
}

fn is_sensitive_filename_lower(lower: &str) -> bool {
    if lower == ".env" {
        return true;
    }
    if let Some(suffix) = lower.strip_prefix(".env.") {
        return !SAFE_DOTENV_TEMPLATE_SUFFIXES.contains(&suffix);
    }
    if SENSITIVE_EXACT_FILENAMES.contains(&lower) {
        return true;
    }
    if lower.ends_with(".json")
        && (lower.starts_with("client_secret")
            || lower.starts_with("service-account")
            || lower.starts_with("service_account"))
    {
        return true;
    }

    // 与 std::path::Path::extension 保持相同的前导点语义：`.npmrc` 视为无扩展名，
    // `.secret.pem` 与 `cert.pem` 的扩展名均为 `pem`。
    let without_leading_dot = lower.strip_prefix('.').unwrap_or(lower);
    if let Some((_, ext)) = without_leading_dot.rsplit_once('.')
        && SENSITIVE_EXTS.contains(&ext)
    {
        return true;
    }

    false
}

/// 判定给定路径是否命中不可覆盖的敏感凭据与私钥防火墙。
///
/// 跨 Windows 与 POSIX 路径统一做大小写不敏感匹配，并透明兼容 Windows `\\?\` /
/// `\\?\UNC\` 扩展长度前缀。命中以下任一类别即返回 `true`：
///
/// 1. **敏感父目录/目录组件**：`.ssh`、`.gnupg`、`.aws`、`.azure`、`.kube`、
///    `.solana`、`private-credentials`；
/// 2. **Dotenv 密钥文件**：`.env`、`.envrc` 及除安全模板后缀（`.env.example`、
///    `.env.sample`、`.env.template`、`.env.dist`、`.env.defaults`、`.env.schema`）外的
///    任意 `.env.<suffix>`（如 `.env.local`、`.env.production`）；
/// 3. **私钥、证书与密码库**：扩展名 `pem`、`key`、`pfx`、`p12`、`jks`、`keystore`、
///    `kdbx`、`ovpn`、`age`、`ppk`，以及 `id_rsa`、`id_ed25519`、`authorized_keys`、
///    `known_hosts` 等 SSH 文件；
/// 4. **云厂商、包管理器与基础设施凭据**：`.npmrc`、`.pypirc`、`.netrc`、`_netrc`、
///    `.git-credentials`、`.pgpass`、`.my.cnf`、`.s3cfg`、`credentials.json`、
///    `gcloud-credentials.json`、`terraform.tfstate`、`terraform.tfstate.backup`，以及
///    `client_secret*.json`、`service-account*.json` / `service_account*.json`。
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use dowse::is_sensitive_path;
///
/// assert!(is_sensitive_path(Path::new(r"\\?\C:\Users\dev\.ssh\id_ed25519")));
/// assert!(is_sensitive_path(Path::new("/srv/app/.env.production")));
/// assert!(is_sensitive_path(Path::new("certs/server.key")));
///
/// // 公开提交的配置模板与常规源码文件绝不误拦。
/// assert!(!is_sensitive_path(Path::new("/srv/app/.env.example")));
/// assert!(!is_sensitive_path(Path::new("src/keyboard.rs")));
/// ```
pub fn is_sensitive_path(path: &Path) -> bool {
    let lossy = path.to_string_lossy();
    let mut last_segment: Option<&str> = None;
    for seg in normalized_segments(&lossy) {
        if SENSITIVE_DIR_NAMES
            .iter()
            .any(|dir| seg.eq_ignore_ascii_case(dir))
        {
            return true;
        }
        last_segment = Some(seg);
    }

    let Some(file_name) = last_segment else {
        return false;
    };
    is_sensitive_filename_lower(&file_name.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{is_safe_dotenv_template, is_sensitive_path};

    #[test]
    fn blocks_sensitive_parent_directories_across_windows_verbatim_and_posix() {
        let blocked = [
            r"\\?\C:\Users\dev\.ssh\config",
            r"\\?\C:\Users\dev\.SSH\id_rsa.pub",
            r"\\?\UNC\fileserver\private-credentials\prod-db.txt",
            r"C:\Users\lut\.codex\private-credentials\token.dpapi",
            "/home/alice/.gnupg/trustdb.gpg",
            "/home/alice/.aws/credentials",
            "/home/alice/.AWS/config",
            "/home/alice/.azure/accessTokens.json",
            "/home/alice/.kube/config",
            "/home/alice/.solana/id.json",
            "backups/PRIVATE-CREDENTIALS/notes.md",
        ];
        for sample in blocked {
            assert!(
                is_sensitive_path(Path::new(sample)),
                "sensitive parent directory should be blocked: {sample}"
            );
        }
    }

    #[test]
    fn blocks_dotenv_secrets_while_allowing_safe_committed_templates() {
        let blocked = [
            ".env",
            ".ENV",
            "apps/web/.env",
            ".env.local",
            ".env.production",
            ".env.production.local",
            ".env.development",
            ".env.staging",
            ".env.test",
            r"\\?\D:\work\repo\.env.Local",
            ".envrc",
            "/home/dev/project/.ENVRC",
        ];
        for sample in blocked {
            assert!(
                is_sensitive_path(Path::new(sample)),
                "dotenv secret file should be blocked: {sample}"
            );
        }

        let allowed_templates = [
            ".env.example",
            ".env.sample",
            ".env.template",
            ".env.dist",
            ".env.defaults",
            ".env.schema",
            r"\\?\D:\work\repo\.ENV.EXAMPLE",
            "/srv/app/.env.Template",
        ];
        for sample in allowed_templates {
            assert!(
                !is_sensitive_path(Path::new(sample)),
                "safe dotenv template must NOT be blocked: {sample}"
            );
            assert!(
                is_safe_dotenv_template(Path::new(sample)),
                "safe dotenv template should be recognized as extractable template: {sample}"
            );
        }
    }

    #[test]
    fn blocks_private_keys_certificates_and_password_vaults() {
        let blocked = [
            "cert.pem",
            "TLS/FullChain.PEM",
            "server.key",
            "tls.pfx",
            "bundle.p12",
            "android.jks",
            "release.keystore",
            "passwords.kdbx",
            "corp-vpn.ovpn",
            "secrets.yaml.age",
            "bastion.ppk",
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "id_dsa",
            "id_ecdsa_sk",
            "id_ed25519_sk",
            "authorized_keys",
            "known_hosts",
            r"\\?\C:\keys\ID_ED25519",
        ];
        for sample in blocked {
            assert!(
                is_sensitive_path(Path::new(sample)),
                "key/cert/vault path should be blocked: {sample}"
            );
        }
    }

    #[test]
    fn blocks_package_cloud_database_and_terraform_credentials() {
        let blocked = [
            ".npmrc",
            ".pypirc",
            ".netrc",
            "_netrc",
            ".git-credentials",
            ".pgpass",
            ".my.cnf",
            ".s3cfg",
            "credentials.json",
            "gcloud-credentials.json",
            "terraform.tfstate",
            "terraform.tfstate.backup",
            "client_secret.json",
            "client_secret_123.json",
            "CLIENT_SECRET_oauth_google.JSON",
            "service-account.json",
            "service-account-prod-99.json",
            "service_account.json",
            "service_account_gcp.json",
        ];
        for sample in blocked {
            assert!(
                is_sensitive_path(Path::new(sample)),
                "credential/state file should be blocked: {sample}"
            );
        }
    }

    #[test]
    fn zero_false_positives_on_normal_project_files() {
        let safe_files = [
            "keyboard.rs",
            "src/input/keyboard.rs",
            "assets/monkey.png",
            "crates/dowse/src/secret_guard.rs",
            "src/services/auth_service.ts",
            "src/components/credentials_form.svelte",
            "src/components/credentials_dialog.svelte",
            "src/config/env.ts",
            "docs/private-credentials-guide.md",
            "src/client_secret_parser.rs",
            "src/service_account_types.ts",
            "package.json",
            "tsconfig.json",
            ".gitignore",
            "Dockerfile",
            r"\\?\中文卷名\项目\设计说明.md",
            "",
            r"C:\",
            "/",
        ];
        for sample in safe_files {
            assert!(
                !is_sensitive_path(Path::new(sample)),
                "normal project path must NOT be blocked: {sample}"
            );
        }
        assert!(is_sensitive_path(Path::new(
            r"\\?\中文卷名\项目\.env.local"
        )));
    }

    #[test]
    fn blocks_win32_trailing_dots_and_spaces_bypass_and_aligns_safe_templates() {
        let blocked = [
            "id_rsa.",
            "id_rsa   ",
            "id_ed25519. .",
            "C:\\Users\\dev\\.ssh.\\config",
            "C:\\Users\\dev\\.ssh \\known_hosts.",
            "D:\\repo\\.env .",
            "D:\\repo\\.env...",
            "D:\\repo\\.env.production.",
            "D:\\repo\\server.key.",
            "D:\\repo\\cert.pem ",
            "D:\\repo\\private-credentials.\\db.txt",
        ];
        for sample in blocked {
            assert!(
                is_sensitive_path(Path::new(sample)),
                "Win32 trailing dot/space variant must be blocked: {sample:?}"
            );
        }

        for tpl in ["D:\\repo\\.env.example.", "D:\\repo\\.env.template "] {
            assert!(!is_sensitive_path(Path::new(tpl)));
            assert!(is_safe_dotenv_template(Path::new(tpl)));
        }
    }
}
