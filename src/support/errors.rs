//! 8 个错误码与中文文案，1:1 对齐参考实现 `last/src/errors.js` + `error-messages.js`。

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    NotFound,
    SpawnFailed,
    PortBusyNonHttp,
    Timeout,
    DshExited,
    Unreachable,
    RendererFailed,
    AuthRequired,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::SpawnFailed => "spawn_failed",
            Self::PortBusyNonHttp => "port_busy_non_http",
            Self::Timeout => "timeout",
            Self::DshExited => "dsh_exited",
            Self::Unreachable => "unreachable",
            Self::RendererFailed => "renderer_failed",
            Self::AuthRequired => "auth_required",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::NotFound => {
                "未找到 dsh。请先安装 @deepseek-ai/dsh，或设置环境变量 DSH_X_BIN 为可执行文件路径。"
            }
            Self::SpawnFailed => "启动 dsh 失败。请检查 DSH_X_BIN / 安装是否完整后重试。",
            Self::PortBusyNonHttp => {
                "目标端口已被其它程序占用（非 HTTP）。请更换 DSH_X_PORT 或释放该端口后重试。"
            }
            Self::Timeout => "dsh web 未在时限内就绪。请查看终端中 dsh 日志后重试。",
            Self::DshExited => "dsh 已退出。可点击重试重新启动。",
            Self::Unreachable => "本地服务不可达（可能已停止）。可点击重试。",
            Self::RendererFailed => "页面加载失败。可点击重试。",
            Self::AuthRequired => {
                "dsh web 未能完成启动认证。请点击重试；若仍失败，请确认本机 dsh 版本支持 web 启动令牌。"
            }
        }
    }
}

/// 一个可展示的故障：错误码 + 补充细节（细节只进日志/错误页小字）
#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    pub detail: String,
}

impl Failure {
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }

    pub fn code_only(code: Code) -> Self {
        Self { code, detail: String::new() }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{}", self.code.as_str())
        } else {
            write!(f, "{} ({})", self.code.as_str(), self.detail)
        }
    }
}
