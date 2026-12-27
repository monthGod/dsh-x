//! 错误码与中文文案。`port_busy` 取代了旧的 `port_busy_non_http` / `auth_required`：
//! 端口被占只有一种处理方式（报错、不换端口），拆成两个码反而让文案互相矛盾。

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    NotFound,
    SpawnFailed,
    /// 监听端口被别的进程占着，壳拒绝换端口（换端口会断掉隧道/反代）
    PortBusy,
    Timeout,
    DshExited,
    Unreachable,
    RendererFailed,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::SpawnFailed => "spawn_failed",
            Self::PortBusy => "port_busy",
            Self::Timeout => "timeout",
            Self::DshExited => "dsh_exited",
            Self::Unreachable => "unreachable",
            Self::RendererFailed => "renderer_failed",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::NotFound => {
                "未找到 dsh。请先安装 @deepseek-ai/dsh，或设置环境变量 DSH_X_BIN 为可执行文件路径。"
            }
            Self::SpawnFailed => "启动 dsh 失败。请检查 DSH_X_BIN / 安装是否完整后重试。",
            Self::PortBusy => "监听端口被其它程序占用。请释放该端口，或把占用它的程序换到别的端口。",
            Self::Timeout => "dsh web 未在时限内就绪。请查看终端中 dsh 日志后重试。",
            Self::DshExited => "dsh 已退出。可点击重试重新启动。",
            Self::Unreachable => "本地服务不可达（可能已停止）。可点击重试。",
            Self::RendererFailed => "页面加载失败。可点击重试。",
        }
    }
}

/// 一个可展示的故障：错误码 + 补充细节（细节只进日志/错误页小字）
#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    pub detail: String,
    /// 可选的大标题。静态文案里写不进端口号，而「哪个端口被谁占了」正是
    /// 这类故障唯一有用的信息，所以允许调用点改标题。
    pub title: Option<String>,
}

impl Failure {
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into(), title: None }
    }

    pub fn code_only(code: Code) -> Self {
        Self { code, detail: String::new(), title: None }
    }

    /// 换掉错误页的 h1（默认用 `Code::message()`）
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 错误页上要显示的大标题
    pub fn heading(&self) -> &str {
        self.title.as_deref().unwrap_or_else(|| self.code.message())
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
