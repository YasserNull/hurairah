// Search backends. Each one is a query address and a parser for its answer; downloading is left to
// the caller (curl through Fetcher), so every parser can be tested on saved answers.
// The web search is DuckDuckGo's HTML page by default, or a SearXNG instance given with --searx.
// GitHub, arXiv, Wikipedia, crates.io and npm have their own free search APIs that need no key.
// PyPI has no search API (its search page is meant for people), so it is left out.

use super::html;
use super::url;
use crate::json::{self, Json};

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub from: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Backend {
    Ddg,
    Searx(String),
    Github,
    Wikipedia(String), // language code: "en", "ar"
    Arxiv,
    Crates,
    Npm,
}

impl Backend {
    // the names the model may ask for in its plan
    pub fn named(name: &str, searx: Option<&str>) -> Option<Backend> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "web" => match searx {
                Some(s) => Backend::Searx(s.to_string()),
                None => Backend::Ddg,
            },
            "github" => Backend::Github,
            "wikipedia" | "wiki" => Backend::Wikipedia("en".into()),
            "arxiv" | "papers" => Backend::Arxiv,
            "crates" | "crates.io" | "rust" => Backend::Crates,
            "npm" => Backend::Npm,
            n if n.starts_with("wikipedia:") && n.len() <= 16 => Backend::Wikipedia(n[10..].to_string()),
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Backend::Ddg => "duckduckgo",
            Backend::Searx(_) => "searxng",
            Backend::Github => "github",
            Backend::Wikipedia(_) => "wikipedia",
            Backend::Arxiv => "arxiv",
            Backend::Crates => "crates.io",
            Backend::Npm => "npm",
        }
    }

    pub fn url(&self, q: &str) -> String {
        let e = url::encode(q);
        match self {
            Backend::Ddg => format!("https://html.duckduckgo.com/html/?q={}", e),
            Backend::Searx(base) => format!("{}/search?q={}&format=json", base.trim_end_matches('/'), e),
            Backend::Github => format!("https://api.github.com/search/repositories?q={}&per_page=10", e),
            Backend::Wikipedia(lang) => {
                let lang: String = lang.chars().filter(|c| c.is_ascii_alphabetic() || *c == '-').collect();
                format!("https://{}.wikipedia.org/w/api.php?action=opensearch&search={}&limit=10&namespace=0&format=json", lang, e)
            }
            Backend::Arxiv => format!("https://export.arxiv.org/api/query?search_query=all:{}&start=0&max_results=10", e),
            Backend::Crates => format!("https://crates.io/api/v1/crates?q={}&per_page=10", e),
            Backend::Npm => format!("https://registry.npmjs.org/-/v1/search?text={}&size=10", e),
        }
    }

    pub fn headers(&self) -> Vec<&'static str> {
        match self {
            Backend::Github => vec!["Accept: application/vnd.github+json", "X-GitHub-Api-Version: 2022-11-28"],
            Backend::Searx(_) | Backend::Crates | Backend::Npm | Backend::Wikipedia(_) => vec!["Accept: application/json"],
            _ => vec![],
        }
    }

    pub fn parse(&self, status: u16, body: &str) -> Result<Vec<Hit>, String> {
        if status == 403 || status == 429 {
            return Err(match self {
                Backend::Github => "GitHub search limit reached (10 a minute without a token), waiting".into(),
                _ => format!("{} refused the search ({})", self.name(), status),
            });
        }
        if status != 200 {
            return Err(format!("{} answered {}", self.name(), status));
        }
        match self {
            Backend::Ddg => parse_ddg(body),
            Backend::Searx(_) => parse_searx(body),
            Backend::Github => parse_github(body),
            Backend::Wikipedia(_) => parse_wikipedia(body),
            Backend::Arxiv => Ok(parse_arxiv(body)),
            Backend::Crates => parse_crates(body),
            Backend::Npm => parse_npm(body),
        }
    }
}

fn clean(s: &str) -> String {
    let t = html::to_text(s);
    t.text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_ddg(body: &str) -> Result<Vec<Hit>, String> {
    let lower = body.to_ascii_lowercase();
    if lower.contains("anomaly-modal") || lower.contains("bots use duckduckgo too") {
        // a human check: never answered by the tool
        return Err("DuckDuckGo asked to check that a person is searching; try again later or use --searx".into());
    }
    let mut hits: Vec<Hit> = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("result__a") {
        let tag_start = rest[..i].rfind('<').unwrap_or(0);
        let after = &rest[tag_start..];
        let tag_end = match after.find('>') {
            Some(e) => e,
            None => break,
        };
        let tag = &after[1..tag_end];
        let close = after.find("</a>").unwrap_or(after.len());
        let title = clean(&after[tag_end + 1..close.max(tag_end + 1)]);
        rest = &after[close.min(after.len())..];
        let href = match html::attr(tag, "href") {
            Some(h) => h,
            None => continue,
        };
        let full = if href.starts_with("//") { format!("https:{}", href) } else { href };
        let mut target = match url::parse(&full) {
            Some(u) => u,
            None => continue,
        };
        if target.hostname().ends_with("duckduckgo.com") {
            if target.path_only() == "/y.js" {
                continue; // an ad
            }
            match url::query_param(&target, "uddg").and_then(|u| url::parse(&u)) {
                Some(u) => target = u,
                None => continue,
            }
        }
        // the snippet comes before the next result
        let next = rest.find("result__a").unwrap_or(rest.len());
        let snippet = match rest[..next].find("result__snippet") {
            Some(s) => {
                let from = rest[s..].find('>').map(|g| s + g + 1).unwrap_or(s);
                let to = rest[from..].find("</a>").or_else(|| rest[from..].find("</td>")).map(|e| from + e).unwrap_or(from);
                clean(&rest[from..to.min(next.max(from))])
            }
            None => String::new(),
        };
        let u = target.to_string();
        if !hits.iter().any(|h| h.url == u) {
            hits.push(Hit { url: u, title, snippet, from: "duckduckgo" });
        }
    }
    Ok(hits)
}

// "git+https://github.com/a/b.git", "git://github.com/a/b" -> "https://github.com/a/b"
pub fn repo_url(s: &str) -> String {
    let s = s.trim().trim_start_matches("git+");
    let s = if let Some(r) = s.strip_prefix("git://") { format!("https://{}", r) } else { s.to_string() };
    let s = if let Some(r) = s.strip_prefix("git@github.com:") { format!("https://github.com/{}", r) } else { s };
    s.trim_end_matches('/').trim_end_matches(".git").to_string()
}

fn parse_json(body: &str, who: &str) -> Result<Json, String> {
    json::parse(body).map_err(|e| format!("{} sent bad JSON: {}", who, e))
}

pub fn parse_searx(body: &str) -> Result<Vec<Hit>, String> {
    let v = parse_json(body, "SearXNG (is format=json allowed in its settings?)")?;
    Ok(v.get("results")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|r| {
            Some(Hit {
                url: r.get("url")?.as_str()?.to_string(),
                title: r.get("title").and_then(Json::as_str).unwrap_or("").to_string(),
                snippet: r.get("content").and_then(Json::as_str).unwrap_or("").to_string(),
                from: "searxng",
            })
        })
        .collect())
}

pub fn parse_github(body: &str) -> Result<Vec<Hit>, String> {
    let v = parse_json(body, "GitHub")?;
    Ok(v.get("items")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|r| {
            let stars = r.get("stargazers_count").and_then(Json::as_f64).unwrap_or(0.0);
            let lang = r.get("language").and_then(Json::as_str).unwrap_or("");
            let desc = r.get("description").and_then(Json::as_str).unwrap_or("");
            Some(Hit {
                url: r.get("html_url")?.as_str()?.to_string(),
                title: r.get("full_name").and_then(Json::as_str).unwrap_or("").to_string(),
                snippet: format!("{} ({} stars{}{})", desc, stars as u64, if lang.is_empty() { "" } else { ", " }, lang),
                from: "github",
            })
        })
        .collect())
}

// opensearch answers [query, [titles], [descriptions], [links]]
pub fn parse_wikipedia(body: &str) -> Result<Vec<Hit>, String> {
    let v = parse_json(body, "Wikipedia")?;
    let col = |i: usize| v.at(i).and_then(Json::as_arr).unwrap_or(&[]).to_vec();
    let (titles, descs, links) = (col(1), col(2), col(3));
    Ok(links
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            Some(Hit {
                url: l.as_str()?.to_string(),
                title: titles.get(i).and_then(Json::as_str).unwrap_or("").to_string(),
                snippet: descs.get(i).and_then(Json::as_str).unwrap_or("").to_string(),
                from: "wikipedia",
            })
        })
        .collect())
}

// Atom feed; the PDF link is taken when there is one, since the whole paper is what gets read
pub fn parse_arxiv(body: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for entry in body.split("<entry>").skip(1) {
        let entry = entry.split("</entry>").next().unwrap_or("");
        let field = |name: &str| -> String {
            let open = format!("<{}", name);
            let s = match entry.find(&open).and_then(|i| entry[i..].find('>').map(|j| i + j + 1)) {
                Some(s) => s,
                None => return String::new(),
            };
            let e = entry[s..].find(&format!("</{}>", name)).map(|e| s + e).unwrap_or(s);
            html::decode_entities(&entry[s..e]).split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let mut link = field("id");
        let mut rest = entry;
        while let Some(i) = rest.find("<link") {
            let end = rest[i..].find('>').map(|e| i + e).unwrap_or(rest.len());
            let tag = &rest[i + 1..end];
            if html::attr(tag, "title").as_deref() == Some("pdf") {
                if let Some(h) = html::attr(tag, "href") {
                    link = h;
                }
            }
            rest = &rest[end..];
        }
        if link.is_empty() {
            continue;
        }
        let summary: String = field("summary").chars().take(300).collect();
        hits.push(Hit { url: link.replacen("http://", "https://", 1), title: field("title"), snippet: summary, from: "arxiv" });
    }
    hits
}

pub fn parse_crates(body: &str) -> Result<Vec<Hit>, String> {
    let v = parse_json(body, "crates.io")?;
    let mut hits = Vec::new();
    for c in v.get("crates").and_then(Json::as_arr).unwrap_or(&[]) {
        let name = match c.get("name").and_then(Json::as_str) {
            Some(n) => n,
            None => continue,
        };
        let desc = c.get("description").and_then(Json::as_str).unwrap_or("").trim().to_string();
        let dl = c.get("downloads").and_then(Json::as_f64).unwrap_or(0.0) as u64;
        hits.push(Hit { url: format!("https://docs.rs/{}", name), title: format!("{} (docs)", name), snippet: format!("{} ({} downloads)", desc, dl), from: "crates.io" });
        if let Some(r) = c.get("repository").and_then(Json::as_str) {
            hits.push(Hit { url: repo_url(r), title: format!("{} (source)", name), snippet: desc.clone(), from: "crates.io" });
        }
    }
    Ok(hits)
}

pub fn parse_npm(body: &str) -> Result<Vec<Hit>, String> {
    let v = parse_json(body, "npm")?;
    let mut hits = Vec::new();
    for o in v.get("objects").and_then(Json::as_arr).unwrap_or(&[]) {
        let p = match o.get("package") {
            Some(p) => p,
            None => continue,
        };
        let name = p.get("name").and_then(Json::as_str).unwrap_or("");
        let desc = p.get("description").and_then(Json::as_str).unwrap_or("").to_string();
        let links = p.get("links");
        let npm = links.and_then(|l| l.get("npm")).and_then(Json::as_str).map(str::to_string).unwrap_or_else(|| format!("https://www.npmjs.com/package/{}", name));
        hits.push(Hit { url: npm, title: name.to_string(), snippet: desc.clone(), from: "npm" });
        if let Some(r) = links.and_then(|l| l.get("repository")).and_then(Json::as_str) {
            hits.push(Hit { url: repo_url(r), title: format!("{} (source)", name), snippet: desc, from: "npm" });
        }
    }
    Ok(hits)
}
