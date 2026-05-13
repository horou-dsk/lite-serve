use std::{
    env,
    net::SocketAddr,
    path::{Component, Path, PathBuf},
};

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str};
use tokio::fs;

const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'\\');

#[derive(Clone)]
struct AppState {
    root: PathBuf,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = parse_port()?;
    let root = env::current_dir()?.join("dist");
    let state = AppState { root };
    let app = Router::new().fallback(get(serve_path)).with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;

    println!("Serving ./dist at http://{addr}");
    axum::serve(listener, app).await?;

    Ok(())
}

fn parse_port() -> Result<u16, Box<dyn std::error::Error>> {
    let Some(port) = env::args().nth(1) else {
        return Ok(5000);
    };

    port.parse::<u16>()
        .map_err(|_| format!("invalid port: {port}").into())
}

async fn serve_path(State(state): State<AppState>, uri: Uri) -> Response {
    let request_path = uri.path();
    let relative_path = match request_path_to_relative_path(request_path) {
        Ok(path) => path,
        Err(status) => return status.into_response(),
    };

    let file_path = state.root.join(&relative_path);
    let metadata = match fs::metadata(&file_path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return not_found(request_path).into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    if !is_inside_root(&state.root, &file_path).await {
        return StatusCode::FORBIDDEN.into_response();
    }

    if metadata.is_dir() {
        return match render_directory(&state.root, &file_path, request_path).await {
            Ok(html) => Html(html).into_response(),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
    }

    if metadata.is_file() {
        return match fs::read(&file_path).await {
            Ok(bytes) => file_response(&file_path, bytes),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
    }

    StatusCode::NOT_FOUND.into_response()
}

async fn is_inside_root(root: &Path, path: &Path) -> bool {
    let Ok(root) = fs::canonicalize(root).await else {
        return false;
    };
    let Ok(path) = fs::canonicalize(path).await else {
        return false;
    };

    path.starts_with(root)
}

fn request_path_to_relative_path(request_path: &str) -> Result<PathBuf, StatusCode> {
    let decoded = percent_decode_str(request_path)
        .decode_utf8()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let trimmed = decoded.trim_start_matches('/');
    let path = Path::new(trimmed);
    let mut relative = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }

    Ok(relative)
}

fn file_response(path: &Path, bytes: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref())
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&bytes.len().to_string()).unwrap_or(HeaderValue::from_static("0")),
    );

    (headers, Body::from(bytes)).into_response()
}

async fn render_directory(
    root: &Path,
    directory: &Path,
    request_path: &str,
) -> std::io::Result<String> {
    let mut entries = Vec::new();
    let mut reader = fs::read_dir(directory).await?;

    while let Some(entry) = reader.next_entry().await? {
        let metadata = entry.metadata().await?;
        entries.push(DirectoryEntry {
            name: entry.file_name(),
            is_dir: metadata.is_dir(),
            size: if metadata.is_file() {
                Some(metadata.len())
            } else {
                None
            },
        });
    }

    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.cmp(&right.name))
    });

    let mut html = String::from(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Directory listing</title>
  <style>
    :root {
      color-scheme: light dark;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      line-height: 1.5;
    }
    body {
      margin: 0;
      background: Canvas;
      color: CanvasText;
    }
    main {
      max-width: 960px;
      margin: 0 auto;
      padding: 32px 20px;
    }
    h1 {
      margin: 0 0 20px;
      font-size: 24px;
      font-weight: 650;
      overflow-wrap: anywhere;
    }
    table {
      width: 100%;
      border-collapse: collapse;
    }
    th, td {
      border-bottom: 1px solid color-mix(in srgb, CanvasText 16%, transparent);
      padding: 10px 8px;
      text-align: left;
    }
    th {
      font-size: 13px;
      font-weight: 650;
      color: color-mix(in srgb, CanvasText 70%, transparent);
    }
    a {
      color: LinkText;
      text-decoration: none;
      overflow-wrap: anywhere;
      word-break: normal;
    }
    a:hover {
      text-decoration: underline;
    }
    .kind {
      width: 56px;
      color: color-mix(in srgb, CanvasText 64%, transparent);
      white-space: nowrap;
    }
    .size {
      width: 120px;
      color: color-mix(in srgb, CanvasText 64%, transparent);
      text-align: right;
      white-space: nowrap;
    }
    .action {
      width: 72px;
      text-align: right;
      white-space: nowrap;
    }
    .copy-button {
      border: 1px solid color-mix(in srgb, CanvasText 22%, transparent);
      border-radius: 6px;
      padding: 5px 10px;
      background: Canvas;
      color: CanvasText;
      font: inherit;
      font-size: 13px;
      cursor: pointer;
    }
    .copy-button:hover {
      background: color-mix(in srgb, CanvasText 8%, Canvas);
    }
    @media (max-width: 640px) {
      main {
        padding: 24px 12px;
      }
      th, td {
        padding: 10px 6px;
      }
      .kind, .action {
        display: none;
      }
      .size {
        width: 72px;
      }
    }
    #copy-tip {
      position: fixed;
      left: 50%;
      bottom: 24px;
      transform: translateX(-50%);
      border-radius: 6px;
      padding: 8px 12px;
      background: CanvasText;
      color: Canvas;
      font-size: 14px;
      opacity: 0;
      pointer-events: none;
      transition: opacity 160ms ease;
    }
    #copy-tip.show {
      opacity: 1;
    }
  </style>
</head>
<body>
  <main>
"#,
    );

    html.push_str("    <h1>");
    html.push_str(&escape_html(request_path));
    html.push_str("</h1>\n");
    html.push_str("    <table>\n      <thead><tr><th class=\"name\">名称</th><th class=\"kind\">类型</th><th class=\"size\">大小</th><th class=\"action\">操作</th></tr></thead>\n      <tbody>\n");

    if directory != root {
        let parent_href = parent_href(request_path);
        html.push_str("        <tr><td class=\"name\"><a href=\"");
        html.push_str(&escape_html(&parent_href));
        html.push_str("\">../</a></td><td class=\"kind\">目录</td><td class=\"size\"></td><td class=\"action\"></td></tr>\n");
    }

    for entry in entries {
        let display_name = entry.name.to_string_lossy();
        let href = child_href(request_path, &display_name, entry.is_dir);
        let display_name = if entry.is_dir {
            format!("{display_name}/")
        } else {
            display_name.into_owned()
        };

        html.push_str("        <tr><td class=\"name\"><a class=\"entry-link\" href=\"");
        html.push_str(&escape_html(&href));
        html.push_str("\" data-copy-path=\"");
        html.push_str(&escape_html(&href));
        html.push_str("\">");
        html.push_str(&escape_html(&display_name));
        html.push_str("</a></td><td class=\"kind\">");
        html.push_str(if entry.is_dir { "目录" } else { "文件" });
        html.push_str("</td><td class=\"size\">");
        if let Some(size) = entry.size {
            html.push_str(&format_size(size));
        }
        html.push_str("</td><td class=\"action\"><button class=\"copy-button\" type=\"button\" data-copy-path=\"");
        html.push_str(&escape_html(&href));
        html.push_str("\">复制</button></td></tr>\n");
    }

    html.push_str(
        r#"      </tbody>
    </table>
  </main>
  <div id="copy-tip">已复制访问路径</div>
  <script>
    const tip = document.getElementById('copy-tip');
    let timer;

    function showTip(text) {
      tip.textContent = text;
      tip.classList.add('show');
      clearTimeout(timer);
      timer = setTimeout(() => tip.classList.remove('show'), 1300);
    }

    async function copyText(text) {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        return;
      }

      const textarea = document.createElement('textarea');
      textarea.value = text;
      textarea.style.position = 'fixed';
      textarea.style.opacity = '0';
      document.body.appendChild(textarea);
      textarea.select();
      document.execCommand('copy');
      textarea.remove();
    }

    document.addEventListener('contextmenu', async (event) => {
      const link = event.target.closest('.entry-link');
      if (!link) {
        return;
      }

      event.preventDefault();
      const url = new URL(link.dataset.copyPath, window.location.origin).href;

      try {
        await copyText(url);
        showTip('已复制访问路径');
      } catch {
        showTip('复制失败');
      }
    });

    document.addEventListener('click', async (event) => {
      const button = event.target.closest('.copy-button');
      if (!button) {
        return;
      }

      const url = new URL(button.dataset.copyPath, window.location.origin).href;

      try {
        await copyText(url);
        showTip('已复制访问路径');
      } catch {
        showTip('复制失败');
      }
    });
  </script>
</body>
</html>
"#,
    );

    Ok(html)
}

struct DirectoryEntry {
    name: std::ffi::OsString,
    is_dir: bool,
    size: Option<u64>,
}

fn child_href(request_path: &str, name: &str, is_dir: bool) -> String {
    let mut base = if request_path.ends_with('/') {
        request_path.to_owned()
    } else {
        format!("{request_path}/")
    };

    base.push_str(&encode_path_segment(name));
    if is_dir {
        base.push('/');
    }
    base
}

fn parent_href(request_path: &str) -> String {
    let trimmed = request_path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(index) => format!("{}/", &trimmed[..index]),
    }
}

fn encode_path_segment(segment: &str) -> String {
    percent_encoding::utf8_percent_encode(segment, PATH_SEGMENT_ENCODE_SET).to_string()
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn format_size(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = size as f64;
    let mut unit = 0;

    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{size} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn not_found(path: &str) -> impl IntoResponse {
    (StatusCode::NOT_FOUND, format!("404 Not Found: {path}"))
}
