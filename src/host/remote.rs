//! 远程访问配置：浏览器实际访问的地址 + 允许的 authority。
//!
//! 为什么要有文件而不是纯环境变量：从 Finder / LaunchServices 启动的 .app
//! 拿不到终端里的 `DSH_X_*`，用户也不可能为了改一个地址去写 plist。所以
//! 落一个小 JSON 在数据目录，环境变量仍然优先，方便单次调试。
//!
//! 两个字段对应 dsh web 的两个开关，缺一个就会坏：
//! - `publicUrl` → `--public-url`：决定 launch 链接里写哪个主机名。不设时
//!   dsh 广播的是 `http://127.0.0.1:P`，手机点开必然打不开。
//! - `trustedHosts` → `--trusted-host`：`/api` 的 browser-trust 围栏只放行
//!   这些 authority。`publicUrl` 的 authority 会自动补进去，省得用户两处写。

use std::path::PathBuf;

/// 数据目录下的文件名
const FILE_NAME: &str = "remote.json";

/// 远程访问配置
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Remote {
    /// 固定端口：隧道那边写死了「域名 → 本机端口」，就别让端口自己挑
    pub port: Option<u16>,
    /// 浏览器看到的地址，例如 `https://d.xfeng.cc`
    pub public_url: Option<String>,
    /// 额外的受信 authority（`host` 或 `host:port`），可重复
    pub trusted_hosts: Vec<String>,
}

impl Remote {
    /// 配置文件路径：`~/Library/Application Support/DSH X/remote.json`
    pub fn path() -> PathBuf {
        crate::support::paths::support_dir(FILE_NAME)
    }

    /// 读配置：文件 → 环境变量覆盖 → 归一化
    pub fn load() -> Self {
        let mut remote = Self::from_file();
        if let Some(url) = crate::support::env::opt("DSH_X_PUBLIC_URL") {
            remote.public_url = Some(url);
        }
        if let Some(list) = crate::support::env::opt("DSH_X_TRUSTED_HOSTS") {
            remote.trusted_hosts.extend(split_list(&list));
        }
        remote.normalize()
    }

    /// 环境变量是否正在覆盖文件（界面据此提示「你在表单里改的不生效」）
    pub fn env_override() -> bool {
        crate::support::env::opt("DSH_X_PUBLIC_URL").is_some()
            || crate::support::env::opt("DSH_X_TRUSTED_HOSTS").is_some()
    }

    /// 只看文件里写了什么（界面编辑用：env 是调试用的临时覆盖，不该出现在表单里）
    pub fn file() -> Self {
        Self::from_file().cleaned()
    }

    /// 只读文件，缺失或写坏都当作「没配置」，不影响启动
    fn from_file() -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path()) else {
            return Self::default();
        };
        Self::from_json(&text).unwrap_or_default()
    }

    /// 解析配置正文；坏 JSON 返回 `None`
    pub fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let port = value
            .get("port")
            .and_then(|v| v.as_u64())
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p != 0);
        let public_url = value
            .get("publicUrl")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let trusted_hosts = value
            .get("trustedHosts")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(Self {
            port,
            public_url,
            trusted_hosts,
        })
    }

    /// 去空白、去空项、去重，并按文件里字面的值清理（不派生任何东西）
    pub fn cleaned(mut self) -> Self {
        self.public_url = self
            .public_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        self.trusted_hosts = clean_hosts(self.trusted_hosts);
        self
    }

    /// 去空白、去空项、去重、去掉 URL 结尾的 `/`，并把公网 authority 补进白名单
    pub fn normalize(mut self) -> Self {
        self = self.cleaned();
        if let Some(authority) = self.public_url.as_deref().and_then(authority_of) {
            self.trusted_hosts.push(authority);
            self.trusted_hosts = clean_hosts(self.trusted_hosts);
        }
        self
    }

    /// 写回文件：清理 → 校验 → 原子写。返回实际落盘的值（已清理）
    ///
    /// 校验失败只回原因、不落盘：界面拿这句中文直接显示在表单下面。
    pub fn save(&self) -> Result<Self, String> {
        let remote = self.clone().cleaned();
        remote.validate()?;
        crate::support::fsx::atomic_write(&Self::path(), remote.to_json().as_bytes(), None);
        Ok(remote)
    }

    /// 界面提交的 JSON → 配置；JSON 坏掉也算校验失败
    pub fn from_payload(json: &str) -> Result<Self, String> {
        Self::from_json(json).ok_or_else(|| "配置不是合法的 JSON".to_string())
    }

    /// 字段级校验：只查「一定错」的东西，不替用户猜
    pub fn validate(&self) -> Result<(), String> {
        if let Some(url) = self.public_url.as_deref() {
            let scheme_ok = url.starts_with("http://") || url.starts_with("https://");
            if !scheme_ok {
                return Err(format!("公网地址要以 http:// 或 https:// 开头（现在是 {url}）"));
            }
            match authority_of(url) {
                Some(a) if !a.contains(char::is_whitespace) => {}
                _ => return Err(format!("公网地址里没有可用的主机名（现在是 {url}）")),
            }
            if url.contains(['?', '#']) {
                return Err("公网地址只填到域名（不要带 ? 或 #）".to_string());
            }
        }
        for host in &self.trusted_hosts {
            if host.contains("://") {
                return Err(format!("受信地址不要带协议头，只填 host 或 host:端口（{host}）"));
            }
            if host.contains(['/', '?', '#']) || host.contains(char::is_whitespace) {
                return Err(format!("受信地址里不能有空格、斜杠或问号（{host}）"));
            }
        }
        Ok(())
    }

    /// 落盘用的正文：保留字段说明（JSON 没有注释，只能塞进 `_readme`）
    pub fn to_json(&self) -> String {
        let port = match self.port {
            Some(p) => p.to_string(),
            None => "null".to_string(),
        };
        let public_url = match self.public_url.as_deref() {
            Some(u) => serde_json::Value::String(u.to_string()).to_string(),
            None => "\"\"".to_string(),
        };
        let hosts = self
            .trusted_hosts
            .iter()
            .map(|h| format!("    {}", serde_json::Value::String(h.clone())))
            .collect::<Vec<_>>()
            .join(",\n");
        let hosts = if hosts.is_empty() {
            "[]".to_string()
        } else {
            format!("[\n{hosts}\n  ]")
        };
        format!(
            "{{\n  \"_readme\": [\n    \"port：固定本机监听端口，隧道/反向代理那边要跟它对齐；留空用 3080\",\n    \"publicUrl：浏览器实际访问的地址，例如 https://d.xfeng.cc\",\n    \"trustedHosts：额外放行的 authority（host 或 host:port），手机走局域网时把 http://192.168.1.5:3080 这类地址的 authority 也加进来\",\n    \"publicUrl 的 authority 会自动进 trustedHosts，不用重复写\",\n    \"端口被别的程序占住时 App 会报错而不会自己换端口——换了隧道那边就对不上了\",\n    \"这份文件由 App 的「工具 → 远程配置…」写入；手改也认，改完点「重新加载远程配置」\"\n  ],\n  \"port\": {port},\n  \"publicUrl\": {public_url},\n  \"trustedHosts\": {hosts}\n}}\n"
        )
    }

    /// 写一份带说明的空模板，已存在就不动（「工具 → 打开配置文件…」的逃生口）
    pub fn ensure_file() -> PathBuf {
        let path = Self::path();
        if !path.is_file() {
            crate::support::fsx::atomic_write(&path, Self::default().to_json().as_bytes(), None);
        }
        path
    }
}

/// 清理受信地址列表：去空白、去空项、去重（保序）
fn clean_hosts(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty() && seen.insert(h.clone()))
        .collect()
}

/// 逗号/空格分隔的列表
fn split_list(text: &str) -> Vec<String> {
    text.split([',', ' ', '\t', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 从 URL 取 authority（去掉协议、路径、默认端口）
pub(crate) fn authority_of(url: &str) -> Option<String> {
    let rest = match url.find("://") {
        Some(i) => &url[i + 3..],
        None => url,
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .trim();
    if authority.is_empty() {
        return None;
    }
    // 浏览器发 Host: 头时不带默认端口，白名单也要一致才匹配得上
    let stripped = if let Some(host) = authority.strip_suffix(":443") {
        if url.starts_with("https://") {
            host
        } else {
            authority
        }
    } else if let Some(host) = authority.strip_suffix(":80") {
        if url.starts_with("http://") {
            host
        } else {
            authority
        }
    } else {
        authority
    };
    Some(stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::{authority_of, split_list, Remote};

    #[test]
    fn authority_drops_scheme_path_and_default_port() {
        assert_eq!(authority_of("https://d.xfeng.cc").as_deref(), Some("d.xfeng.cc"));
        assert_eq!(authority_of("https://d.xfeng.cc/ui/").as_deref(), Some("d.xfeng.cc"));
        assert_eq!(authority_of("https://d.xfeng.cc:443").as_deref(), Some("d.xfeng.cc"));
        assert_eq!(authority_of("http://192.168.1.5:3380").as_deref(), Some("192.168.1.5:3380"));
        assert_eq!(authority_of("http://192.168.1.5:80").as_deref(), Some("192.168.1.5"));
        assert_eq!(authority_of("https://d.xfeng.cc:8443/x").as_deref(), Some("d.xfeng.cc:8443"));
        assert_eq!(authority_of("   "), None);
    }

    #[test]
    fn public_url_authority_joins_the_allow_list_once() {
        let remote = Remote {
            port: None,
            public_url: Some("https://d.xfeng.cc/".into()),
            trusted_hosts: vec!["d.xfeng.cc".into(), " 10.0.0.2:3080 ".into(), "".into()],
        }
        .normalize();
        assert_eq!(remote.public_url.as_deref(), Some("https://d.xfeng.cc"));
        assert_eq!(remote.trusted_hosts, vec!["d.xfeng.cc", "10.0.0.2:3080"]);
    }

    #[test]
    fn port_is_optional_and_validated() {
        let with = Remote::from_json(r#"{"port":3280,"publicUrl":"https://d.xfeng.cc"}"#).expect("合法");
        assert_eq!(with.port, Some(3280));
        // 0 / 非法值当作没写
        assert_eq!(Remote::from_json(r#"{"port":0}"#).expect("合法").port, None);
        assert_eq!(Remote::from_json(r#"{"port":70000}"#).expect("合法").port, None);
        assert_eq!(Remote::from_json(r#"{"publicUrl":"https://a"}"#).expect("合法").port, None);
    }

    #[test]
    fn json_is_parsed_leniently() {
        let remote = Remote::from_json(r#"{"publicUrl":"https://a.example","trustedHosts":["b.example"]}"#)
            .expect("合法 JSON");
        assert_eq!(remote.public_url.as_deref(), Some("https://a.example"));
        assert_eq!(remote.trusted_hosts, vec!["b.example"]);
        // 模板里的空串不该变成空项
        let empty = Remote::from_json(r#"{"publicUrl":"","trustedHosts":[]}"#)
            .expect("空模板")
            .normalize();
        assert_eq!(empty.public_url, None);
        assert!(empty.trusted_hosts.is_empty());
        assert!(Remote::from_json("不是 JSON").is_none());
    }

    #[test]
    fn list_split_accepts_commas_and_spaces() {
        assert_eq!(
            split_list("a.example, b.example:3080  c.example"),
            vec!["a.example", "b.example:3080", "c.example"]
        );
    }
}
