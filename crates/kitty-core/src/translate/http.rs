//! HTTP 传输层：抽象接口 + curl 子进程实现（不新增依赖）。
//!
//! 只支持翻译用到的 POST / GET；流式（SSE）时逐行回调。
//! 红线：错误信息只含状态/退出类别，不带 URL、请求头或密钥。

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// 请求描述。
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout_secs: u64,
    pub streaming: bool,
}

/// 逐行回调的返回：继续读或中止（取消时 kill 掉子进程）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Abort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    /// true = 网络不可用 / 超时 / 连不上。
    pub network: bool,
    pub status: Option<u16>,
}

impl TransportError {
    pub fn network() -> Self {
        TransportError {
            network: true,
            status: None,
        }
    }
    pub fn status(code: u16) -> Self {
        TransportError {
            network: false,
            status: Some(code),
        }
    }
    pub fn service() -> Self {
        TransportError {
            network: false,
            status: None,
        }
    }
}

/// 传输抽象：测试用 mock 替换。
pub trait Transport: Send + Sync {
    fn send(
        &self,
        request: &HttpRequest,
        on_line: &mut dyn FnMut(&str) -> Flow,
    ) -> Result<String, TransportError>;
}

/// 用 `curl` 子进程发请求。
pub struct CurlTransport;

impl Transport for CurlTransport {
    fn send(
        &self,
        request: &HttpRequest,
        on_line: &mut dyn FnMut(&str) -> Flow,
    ) -> Result<String, TransportError> {
        let mut cmd = Command::new("curl");
        cmd.arg("-sS")
            .arg("-L")
            // 部分免费接口（如 index-translate.bilibili.com）的 IPv6 地址在本机会一直
            // 卡到超时，强制走 IPv4 能立刻返回。
            .arg("-4")
            .arg("--max-time")
            .arg(request.timeout_secs.to_string())
            .arg("-X")
            .arg(request.method);
        if request.streaming {
            cmd.arg("-N");
        }
        cmd.arg("-w").arg("\n%{http_code}");
        for (name, value) in &request.headers {
            cmd.arg("-H").arg(format!("{name}: {value}"));
        }
        if request.body.is_some() {
            if request.method == "POST" {
                cmd.arg("--data-binary").arg("@-");
            }
        }
        cmd.arg(&request.url);
        cmd.stdin(if request.body.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|_| TransportError::network())?;
        if let Some(body) = request.body.clone() {
            if let Some(mut stdin) = child.stdin.take() {
                std::thread::spawn(move || {
                    let _ = stdin.write_all(body.as_bytes());
                });
            }
        }
        let stdout = child.stdout.take().ok_or_else(TransportError::service)?;
        let mut reader = BufReader::new(stdout);
        let mut buffer = String::new();
        let mut full = String::new();
        let mut last_line = String::new();
        let mut aborted = false;
        loop {
            buffer.clear();
            match reader.read_line(&mut buffer) {
                Ok(0) => break,
                Ok(_) => {
                    let line = buffer.trim_end_matches(['\r', '\n']);
                    // 最后一行是 curl 追加的 HTTP 状态码（-w）。
                    last_line.clear();
                    last_line.push_str(line);
                    if matches!(on_line(line), Flow::Abort) {
                        let _ = child.kill();
                        aborted = true;
                        break;
                    }
                    if !request.streaming {
                        full.push_str(line);
                        full.push('\n');
                    } else {
                        full.push_str(line);
                        full.push('\n');
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TransportError::network());
                }
            }
        }
        let status = child.wait().map_err(|_| TransportError::service())?;
        if aborted {
            return Err(TransportError::service());
        }
        let code: Option<u16> = last_line.trim().parse().ok();
        if !status.success() {
            return Err(match status.code() {
                Some(6) | Some(7) | Some(28) | Some(35) | Some(52) | Some(56) => {
                    TransportError::network()
                }
                _ => TransportError::service(),
            });
        }
        match code {
            Some(200..=299) => {
                // 去掉追加的最后一行状态码（full 里也含它；解析方忽略即可，但这里清掉干净）
                if let Some(pos) = full.rfind(&last_line) {
                    full.truncate(pos);
                }
                Ok(full)
            }
            Some(code) => Err(TransportError::status(code)),
            None => Err(TransportError::service()),
        }
    }
}

/// 空实现占位（供无网络调用方使用）。
pub struct NoopTransport;

impl Transport for NoopTransport {
    fn send(
        &self,
        _request: &HttpRequest,
        _on_line: &mut dyn FnMut(&str) -> Flow,
    ) -> Result<String, TransportError> {
        Err(TransportError::network())
    }
}

/// 共享取消标记；`is_cancelled` 回调可直接用它。
pub type CancelFlag = Arc<std::sync::atomic::AtomicBool>;

pub fn is_cancelled(flag: &CancelFlag) -> bool {
    flag.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn cancel(flag: &CancelFlag) {
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_transport_reports_network() {
        let t = NoopTransport;
        let req = HttpRequest {
            method: "GET",
            url: "https://example.invalid".into(),
            headers: Vec::new(),
            body: None,
            timeout_secs: 1,
            streaming: false,
        };
        let err = t.send(&req, &mut |_| Flow::Continue).unwrap_err();
        assert!(err.network);
    }
}
