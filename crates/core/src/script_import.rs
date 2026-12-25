//! script_import.go: taking a script from a link: a raw Pine file's, a GitHub
//! file's, or a GitHub Gist's. What comes opens in the editor, which shows its
//! name, its code and whether it runs, to be saved from there.

use std::{net::IpAddr, sync::Arc, time::Duration};

use rb_lang::{t, tf};
use rb_net::{Http, Request};
use url::Url;

use crate::model::Model;

/// The most a fetched script may hold.
pub const MAX_SCRIPT_BYTES: usize = 1 << 20;
pub const GIST_API: &str = "https://api.github.com/gists/";

/// The dialog that takes a script from a link.
#[derive(Default)]
pub struct ScriptImport {
    pub open: bool,
    pub url: String,
    pub busy: bool,
    pub err: String,
    /// Opened from the indicator list, which it goes back to as it closes.
    pub from_list: bool,
    /// The fetch the dialog waits for.
    pub generation: u64,
    pub task: Option<crate::spawn::Task>,
}

/// A host's addresses; `None` asks the system.
pub type Lookup = Arc<dyn Fn(&str) -> Vec<IpAddr> + Send + Sync>;

/// Fetches scripts from links, refusing all but http and https and hosts on
/// this machine's network, at each redirect too.
#[derive(Clone)]
pub struct ScriptFetcher {
    pub gist_api: String,
    pub lookup: Option<Lookup>,
}

impl Default for ScriptFetcher {
    fn default() -> Self {
        Self { gist_api: GIST_API.into(), lookup: None }
    }
}

fn local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local() || a.is_unspecified() || a.is_multicast() || a.is_broadcast(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => local(IpAddr::V4(v4)),
            None => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local() || a.is_unspecified() || a.is_multicast(),
        },
    }
}

/// How a Gist's page names a file in its #file- anchors.
fn gist_anchor(name: &str) -> String {
    name.to_lowercase().chars().map(|r| if r.is_ascii_lowercase() || r.is_ascii_digit() { r } else { '-' }).collect()
}

impl ScriptFetcher {
    /// Refuses a link that is not http or https, or whose host is this machine
    /// or on its network.
    async fn allowed(&self, u: &Url) -> anyhow::Result<()> {
        let host = u.host_str().unwrap_or("").trim_matches(['[', ']']);
        if !matches!(u.scheme(), "http" | "https") || host.is_empty() {
            anyhow::bail!(t("只能导入 http 或 https 链接"));
        }
        let ips = match (host.parse::<IpAddr>(), &self.lookup) {
            (_, Some(f)) => f(host),
            (Ok(ip), None) => vec![ip],
            (Err(_), None) => tokio::net::lookup_host((host, 80)).await?.map(|a| a.ip()).collect(),
        };
        if ips.into_iter().any(local) {
            anyhow::bail!(t("不能从本机或局域网的地址导入"));
        }
        Ok(())
    }

    /// The script at `link`, and the name of the file it came from.
    pub async fn fetch(&self, http: &Http, link: &str) -> anyhow::Result<(String, String)> {
        let link = link.trim();
        let mut u = match Url::parse(link) {
            Ok(u) => u,
            Err(url::ParseError::RelativeUrlWithoutBase) => anyhow::bail!(t("只能导入 http 或 https 链接")),
            Err(_) => anyhow::bail!(t("链接写得不对")),
        };
        match u.host_str() {
            Some("gist.github.com") => return self.gist(http, &u).await,
            // a file's page: its raw text
            Some("github.com") => {
                let parts: Vec<&str> = u.path().trim_matches('/').splitn(5, '/').collect();
                if let [user, repo, "blob", rev, file] = parts[..] {
                    u = Url::parse(&format!("https://raw.githubusercontent.com/{user}/{repo}/{rev}/{file}"))?;
                }
            }
            _ => {}
        }
        let body = self.get(http, u.clone()).await?;
        let last = u.path().trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        Ok((body, unescape(last)))
    }

    /// The Pine file of the Gist at `u`: the one its #file- anchor names, else
    /// the first ending in .pine, else its first.
    async fn gist(&self, http: &Http, u: &Url) -> anyhow::Result<(String, String)> {
        let id = u.path().trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        if id.is_empty() || id == "." {
            anyhow::bail!(t("链接里没有 Gist 的编号"));
        }
        let body = self.get(http, Url::parse(&format!("{}{id}", self.gist_api))?).await?;
        let g: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let Some(files) = g["files"].as_object().filter(|f| !f.is_empty()) else { anyhow::bail!(t("这个 Gist 里没有文件")) };
        let mut names: Vec<&String> = files.keys().collect();
        names.sort();
        let anchor = u.fragment().map_or("", |f| f.strip_prefix("file-").unwrap_or(f));
        let pick = names
            .iter()
            .find(|n| !anchor.is_empty() && gist_anchor(n) == anchor)
            .or_else(|| names.iter().find(|n| n.to_lowercase().ends_with(".pine")))
            .unwrap_or(&names[0]);
        let file = &files[pick.as_str()];
        let content = file["content"].as_str().unwrap_or_default();
        if file["truncated"] != true && !content.is_empty() {
            return Ok((content.to_string(), pick.to_string()));
        }
        let raw = Url::parse(file["raw_url"].as_str().unwrap_or_default())?;
        Ok((self.get(http, raw).await?, pick.to_string()))
    }

    /// The text at `u`: refused when it is too big, a web page or not text.
    async fn get(&self, http: &Http, mut u: Url) -> anyhow::Result<String> {
        let mut hops = 0;
        let res = loop {
            self.allowed(&u).await?;
            let mut req = Request::get(u.as_str()).header("User-Agent", "RustBar").timeout(Duration::from_secs(15));
            req.no_redirect = true;
            let res = http.send(req).await?;
            let next = res.header("Location").filter(|_| matches!(res.status, 301 | 302 | 303 | 307 | 308));
            let Some(next) = next else { break res };
            u = u.join(next)?;
            hops += 1;
            if hops >= 5 {
                anyhow::bail!(t("跳转太多次"));
            }
        };
        if res.status != 200 {
            anyhow::bail!(tf!("链接打不开：%s", res.status));
        }
        if res.body.len() > MAX_SCRIPT_BYTES {
            anyhow::bail!(t("脚本超过 1 MB，不像是 Pine 脚本"));
        }
        let html = res.header("Content-Type").is_some_and(|c| c.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("text/html")));
        let Ok(text) = std::str::from_utf8(&res.body) else { anyhow::bail!(t("链接里的内容不是文字")) };
        let text = text.trim();
        let lower: String = text.chars().take(9).collect::<String>().to_lowercase();
        if html || lower.starts_with("<!doctype") || lower.starts_with("<html") {
            anyhow::bail!(t("这个链接打开的是网页，不是脚本：请用 raw 链接或 Gist 链接"));
        }
        Ok(text.to_string())
    }
}

fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Model {
    pub fn open_script_import(&mut self) {
        let generation = self.custom.import.generation;
        self.custom.import = ScriptImport { open: true, from_list: self.ind.list, generation, ..Default::default() };
        self.ind.list = false;
        self.publish_ui();
    }

    pub fn close_script_import(&mut self) {
        let im = &mut self.custom.import;
        (im.open, im.generation) = (false, im.generation + 1);
        self.ind.list = im.from_list;
        self.publish_ui();
    }

    /// Takes the script at the dialog's link and opens it in the editor.
    pub fn fetch_script(&mut self) {
        let im = &mut self.custom.import;
        let link = im.url.trim().to_string();
        if link.is_empty() || im.busy {
            return;
        }
        im.generation += 1;
        (im.busy, im.err) = (true, String::new());
        let generation = im.generation;
        let (fetcher, http, post) = (self.custom.fetcher.clone(), self.http.clone(), self.post());
        let task = self.spawn(async move {
            let got = fetcher.fetch(&http, &link).await;
            post.post(move |m| m.script_came(generation, got));
        });
        self.custom.import.task = Some(task);
        self.publish_ui();
    }

    fn script_came(&mut self, generation: u64, got: anyhow::Result<(String, String)>) {
        let im = &mut self.custom.import;
        if !im.open || im.generation != generation {
            return;
        }
        im.busy = false;
        match got {
            Err(e) => im.err = e.to_string(),
            Ok((src, name)) => {
                let title = rb_pine::compile(&src).map_or_else(|_| name.strip_suffix(".pine").unwrap_or(&name).to_string(), |s| s.title.clone());
                im.open = false;
                self.ind.list = im.from_list;
                self.open_editor("", &format!("{src}\n"));
                if let Some(ed) = &mut self.strategy.editor {
                    ed.message = tf!("已取到「%s」，看过代码后保存", title);
                }
            }
        }
        self.publish_ui();
    }
}
