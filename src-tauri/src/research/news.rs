use std::{collections::HashSet, sync::LazyLock, time::Duration};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Days, NaiveDate, Utc};
use futures_util::{StreamExt, stream};
use regex::Regex;
use reqwest::{Client, Url};
use rusqlite::params;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

use super::{Feed, body, host_is, json, save_setting, setting, string, today, web_url};
use crate::{
    commands::AppState,
    instrument::Instrument,
    watchlist::{self, with_database},
};

const CLS: &str =
    "https://www.cls.cn/api/cache?app=CailianpressWeb&name=telegraphList&os=web&sv=8.7.9";
const SINA: &str = "https://zhibo.sina.com.cn/api/zhibo/feed?callback=callback&page=1&page_size=20&zhibo_id=152&tag_id=0&dire=f&dpc=1&pagesize=20&id=4161089&type=0";
const BLOOMBERG: &str = "https://www.bloomberg.com/feeds/markets/news.rss";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Cls,
    Sina,
    Bloomberg,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Article {
    id: String,
    published_at: i64,
    title: String,
    text: String,
    url: String,
    urgent: bool,
    tags: Vec<String>,
    stocks: Vec<Instrument>,
    sentiment: i8,
}

fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("static selector")
}

fn clean(value: &str) -> String {
    if !(value.contains('<') || value.contains('&')) {
        return value.trim().to_owned();
    }
    let doc = Html::parse_fragment(value);
    doc.root_element()
        .text()
        .collect::<String>()
        .trim()
        .to_owned()
}

fn sentiment(text: &str) -> i8 {
    let bullish = [
        "上涨",
        "突破",
        "利好",
        "增长",
        "净流入",
        "增持",
        "回购",
        "创新高",
        "涨停",
    ];
    let bearish = [
        "下跌",
        "亏损",
        "利空",
        "下降",
        "净流出",
        "减持",
        "退市",
        "创新低",
        "跌停",
    ];
    let score = |words: &[&str]| words.iter().filter(|word| text.contains(**word)).count();
    match score(&bullish).cmp(&score(&bearish)) {
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Less => -1,
        _ => 0,
    }
}

fn mainland(input: &str) -> Option<Instrument> {
    Instrument::lookup(input)
        .ok()
        .filter(|item| item.kind == "stock" && matches!(item.market.as_ref(), "SH" | "SZ" | "BJ"))
}

fn array<'a>(value: &'a Value, provider: &str) -> Result<&'a Vec<Value>> {
    value
        .as_array()
        .with_context(|| format!("{provider} 响应缺少列表"))
}

fn cst_timestamp(value: &str) -> Option<i64> {
    let parsed = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").ok()?;
    Some((parsed - chrono::TimeDelta::hours(8)).and_utc().timestamp())
}

fn telegraphs(value: &Value, source: Source) -> Result<Vec<Article>> {
    let cls = matches!(source, Source::Cls);
    let rows = if cls {
        array(&value["data"]["roll_data"], "财联社")?
    } else {
        array(&value["result"]["data"]["feed"]["list"], "新浪财经")?
    };
    Ok(rows
        .iter()
        .filter_map(|row| {
            let id = string(&row["id"]);
            let (published_at, title, text, url, urgent, tags, stocks) = if cls {
                let published_at = row["ctime"]
                    .as_i64()
                    .or_else(|| string(&row["ctime"]).parse().ok())?;
                let title = clean(&string(&row["title"]));
                let text = clean(&string(&row["content"]));
                let url = web_url(&string(&row["shareurl"]))
                    .map(|url| url.to_string())
                    .unwrap_or_else(|| {
                        if id.bytes().all(|byte| byte.is_ascii_digit()) && !id.is_empty() {
                            format!("https://www.cls.cn/telegraph/{id}")
                        } else {
                            String::new()
                        }
                    });
                let level = string(&row["level"]);
                let tags = row["subjects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|tag| string(&tag["subject_name"]))
                    .filter(|tag| !tag.is_empty())
                    .collect();
                let stocks = row["stock_list"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|stock| {
                        ["StockID", "stock_id", "stock_code", "code", "symbol"]
                            .iter()
                            .find_map(|field| mainland(&string(&stock[*field])))
                            .or_else(|| mainland(&string(stock)))
                    })
                    .collect();
                (
                    published_at,
                    title,
                    text,
                    url,
                    !level.is_empty() && level != "C",
                    tags,
                    stocks,
                )
            } else {
                let published_at = cst_timestamp(&string(&row["create_time"]))?;
                let text = clean(&string(&row["rich_text"]));
                let (title, remaining) = text
                    .strip_prefix('【')
                    .and_then(|text| text.split_once('】'))
                    .unwrap_or(("", &text));
                let tags: Vec<_> = row["tag"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|tag| string(&tag["name"]))
                    .filter(|tag| !tag.is_empty())
                    .collect();
                let url = ["docurl", "url", "link", "source_url"]
                    .iter()
                    .find_map(|field| web_url(&string(&row[*field])))
                    .map(|url| url.to_string())
                    .unwrap_or_default();
                (
                    published_at,
                    title.into(),
                    remaining.trim().into(),
                    url,
                    tags.iter().any(|tag| tag == "焦点"),
                    tags,
                    Vec::new(),
                )
            };
            if title.is_empty() && text.is_empty() {
                return None;
            }
            let sentiment = sentiment(&format!("{title}{text}"));
            let id = if id.is_empty() {
                format!("{published_at}:{title}:{text}")
            } else {
                id
            };
            Some(Article {
                id,
                published_at,
                title,
                text,
                url,
                urgent,
                tags,
                stocks,
                sentiment,
            })
        })
        .collect())
}

fn rss(xml: &str) -> Result<Vec<Article>> {
    #[derive(Deserialize)]
    struct Rss {
        channel: Channel,
    }
    #[derive(Deserialize)]
    struct Channel {
        #[serde(rename = "item", default)]
        items: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        title: String,
        #[serde(default)]
        description: String,
        link: String,
        #[serde(rename = "pubDate")]
        date: String,
    }
    let rss: Rss = quick_xml::de::from_str(xml).context("无法解析彭博 RSS")?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for entry in rss.channel.items {
        let url = web_url(entry.link.trim())
            .filter(|url| url.scheme() == "https" && host_is(url, "bloomberg.com"))
            .context("彭博 RSS 原文链接无效")?
            .to_string();
        let published_at = DateTime::parse_from_rfc2822(entry.date.trim())
            .or_else(|_| DateTime::parse_from_str(entry.date.trim(), "%a, %d %b %Y %H:%M:%S GMT"))
            .context("彭博 RSS 发布时间无效")?
            .timestamp();
        let title = clean(&entry.title);
        if title.is_empty() {
            bail!("彭博 RSS 缺少标题");
        }
        if seen.insert(url.clone()) {
            rows.push(Article {
                id: url.clone(),
                published_at,
                title,
                text: clean(&entry.description),
                url,
                urgent: false,
                tags: vec![],
                stocks: vec![],
                sentiment: 0,
            });
        }
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.published_at));
    Ok(rows)
}

async fn fetch_feed(client: &Client, source: Source) -> Result<Vec<Article>> {
    match source {
        Source::Cls => telegraphs(
            &json(&body(client.get(CLS).header("Referer", "https://www.cls.cn/")).await?)?,
            source,
        ),
        Source::Sina => telegraphs(
            &json(
                &body(
                    client
                        .get(SINA)
                        .header("Referer", "https://finance.sina.com.cn/")
                        .query(&[("_", Utc::now().timestamp())]),
                )
                .await?,
            )?,
            source,
        ),
        Source::Bloomberg => rss(&body(
            client
                .get(BLOOMBERG)
                .header("Accept", "application/rss+xml, application/xml, text/xml"),
        )
        .await?),
    }
}

#[tauri::command]
pub(crate) async fn research_news(
    source: Source,
    client: State<'_, Client>,
) -> Result<Feed<Vec<Article>>, String> {
    fetch_feed(&client, source)
        .await
        .map(Feed::new)
        .map_err(|error| format!("{error:#}"))
}

#[derive(Clone, Deserialize, Serialize)]
struct Department {
    name: String,
    url: String,
    #[serde(skip_serializing)]
    listing: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Directory {
    departments: Vec<Department>,
    default_focus: Vec<String>,
    #[serde(default)]
    focus: Vec<String>,
}

static DIRECTORY: LazyLock<Directory> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/policy_departments.json"))
        .expect("embedded official directory")
});

#[tauri::command]
pub(crate) async fn research_policy_directory(
    focus: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<Directory, String> {
    with_database(state.database_path.clone(), move |conn| {
        if let Some(mut focus) = focus {
            let mut seen = HashSet::new();
            focus.retain(|name| {
                DIRECTORY.departments.iter().any(|dept| &dept.name == name)
                    && seen.insert(name.clone())
            });
            save_setting(conn, "policy_focus", &serde_json::to_string(&focus)?)?;
        }
        Ok(Directory {
            departments: DIRECTORY.departments.clone(),
            default_focus: DIRECTORY.default_focus.clone(),
            focus: policy_focus(conn)?,
        })
    })
    .await
}

fn policy_focus(conn: &rusqlite::Connection) -> Result<Vec<String>> {
    Ok(setting(conn, "policy_focus")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| DIRECTORY.default_focus.clone()))
}

#[derive(Serialize)]
pub(crate) struct Policy {
    department: String,
    published: String,
    title: String,
    url: String,
}

#[derive(Serialize)]
pub(crate) struct Policies {
    rows: Vec<Policy>,
    warnings: Vec<String>,
    counts: std::collections::HashMap<String, usize>,
}

static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(20\d{2})[-/年.]?(\d{1,2})[-/月.]?[tT]?(\d{1,2})").unwrap());

fn policy_date(input: &str) -> Option<String> {
    DATE.captures_iter(input).find_map(|date| {
        NaiveDate::from_ymd_opt(
            date[1].parse().ok()?,
            date[2].parse().ok()?,
            date[3].parse().ok()?,
        )
        .filter(|date| *date <= today())
        .map(|date| date.to_string())
    })
}

fn policy_rows(text: &str, base: &Url, department: &str) -> Vec<Policy> {
    let doc = Html::parse_document(text);
    let mut seen = HashSet::new();
    let links = selector("a[href]");
    let mut rows: Vec<_> = doc
        .select(&links)
        .filter_map(|anchor| {
            let url = base.join(anchor.value().attr("href")?).ok()?;
            let domain = base.host_str()?.trim_start_matches("www.");
            if !host_is(&url, domain)
                || web_url(url.as_str()).is_none()
                || url.fragment().is_some()
                || !matches!(
                    url.path().rsplit('.').next(),
                    Some("htm" | "html" | "shtml" | "shtm" | "jsp" | "do" | "aspx")
                )
            {
                return None;
            }
            let text = anchor.text().collect::<String>();
            let title = anchor
                .value()
                .attr("title")
                .filter(|title| title.chars().count() >= 8)
                .unwrap_or(text.trim());
            let title = DATE
                .find(title)
                .filter(|date| {
                    title[date.end()..]
                        .trim_matches([' ', '日', '）', ')'])
                        .is_empty()
                })
                .map(|date| title[..date.start()].trim_end_matches([' ', '（', '(']))
                .unwrap_or(title);
            if title.chars().count() < 8 || title.chars().count() > 165 {
                return None;
            }
            let published = policy_date(url.path()).or_else(|| {
                anchor
                    .ancestors()
                    .skip(1)
                    .take(3)
                    .filter_map(scraper::ElementRef::wrap)
                    .find_map(|parent| {
                        let text = parent.text().collect::<String>();
                        (text.chars().count() <= 240 && parent.select(&links).take(2).count() == 1)
                            .then(|| policy_date(&text))
                            .flatten()
                    })
            })?;
            if !seen.insert(url.to_string()) {
                return None;
            }
            Some(Policy {
                department: department.into(),
                published,
                title: title.into(),
                url: url.to_string(),
            })
        })
        .collect();
    rows.sort_by(|a, b| b.published.cmp(&a.published));
    rows
}

async fn fetch_policy(
    client: &Client,
    department: &Department,
    search: bool,
) -> Result<Vec<Policy>> {
    let name = &department.name;
    let base = web_url(&department.listing).context("该部门没有公开新闻入口")?;
    if name == "国家能源局" {
        let channels = [
            (
                "https://www.nea.gov.cn/policy/ds_40d365c13659452aa06cdb7268d6192e.json",
                "https://www.nea.gov.cn/policy/zxwj.htm",
            ),
            (
                "https://www.nea.gov.cn/xwzx/ds_8839d76f7cb542ca8cbaab7122cc9b83.json",
                "https://www.nea.gov.cn/xwzx/nyyw.htm",
            ),
        ];
        let mut rows = Vec::new();
        for (url, referer) in channels {
            let value = json(&body(client.get(url).header("Referer", referer)).await?)?;
            let base = Url::parse(url)?;
            rows.extend(
                array(&value["datasource"], "国家能源局")?
                    .iter()
                    .filter_map(|row| {
                        let title = ["title", "showTitle"]
                            .iter()
                            .map(|key| clean(&string(&row[*key])))
                            .find(|title| !title.is_empty())?;
                        let published = policy_date(&string(&row["publishTime"]))?;
                        let url = base.join(&string(&row["publishUrl"])).ok()?;
                        if !host_is(&url, "nea.gov.cn") || !url.path().ends_with(".html") {
                            return None;
                        }
                        Some(Policy {
                            department: name.clone(),
                            published,
                            title,
                            url: url.to_string(),
                        })
                    }),
            );
        }
        return Ok(rows);
    }
    if name == "中国证券监督管理委员会" {
        let mut rows = Vec::new();
        for channel in [
            "a1a078ee0bc54721ab6b148884c784a8",
            "8d1c236a98924e38a854bbb9f215efb9",
        ] {
            let url = format!(
                "https://www.csrc.gov.cn/searchList/{channel}?_isAgg=true&_isJson=true&_pageSize=30&_template=index&_rangeTimeGte=&_channelName=&page=1"
            );
            let value = json(&body(client.get(url).header("Referer", base.as_str())).await?)?;
            rows.extend(
                array(&value["data"]["results"], "证监会")?
                    .iter()
                    .filter_map(|row| {
                        let title = clean(&string(&row["title"]));
                        let url = base.join(&string(&row["url"])).ok()?;
                        let published =
                            DateTime::from_timestamp_millis(row["publishedTime"].as_i64()?)?
                                .with_timezone(&chrono_tz::Asia::Shanghai)
                                .date_naive()
                                .to_string();
                        if title.is_empty()
                            || !host_is(&url, "csrc.gov.cn")
                            || !url.path().ends_with(".shtml")
                        {
                            return None;
                        }
                        Some(Policy {
                            department: name.clone(),
                            published,
                            title,
                            url: url.to_string(),
                        })
                    }),
            );
        }
        return Ok(rows);
    }
    if name == "国家金融监督管理总局" {
        let value = json(&body(client.get("https://www.nfra.gov.cn/cbircweb/DocInfo/SelectItemAndDocByItemPId?itemId=914&pageSize=20").header("Referer", "https://www.nfra.gov.cn/cn/view/pages/xinwenzixun/xinwenzixun.html")).await?)?;
        let mut rows = Vec::new();
        for section in array(&value["data"], "金融监管总局")? {
            for row in section["docInfoVOList"].as_array().into_iter().flatten() {
                let title = clean(&string(&row["docTitle"]));
                if title.is_empty() || !string(&row["titleLink"]).is_empty() {
                    continue;
                }
                let Some(published) = policy_date(&string(&row["publishDate"])) else {
                    continue;
                };
                let (Some(doc), Some(item)) = (row["docId"].as_u64(), section["itemId"].as_u64())
                else {
                    continue;
                };
                rows.push(Policy { department: name.clone(), published, title, url: format!("https://www.nfra.gov.cn/cn/view/pages/ItemDetail.html?docId={doc}&itemId={item}") });
            }
        }
        return Ok(rows);
    }
    let text = body(client.get(base.clone())).await?;
    let mut rows = policy_rows(&text, &base, name);
    if name == "国家疾病预防控制局" && rows.is_empty() {
        rows = embedded_policy_rows(&text, &base, name);
    }
    if rows.len() < 8 || search {
        let pages = policy_subpages(&text, &base, if search { 4 } else { 2 });
        for url in pages {
            if let Ok(text) = body(client.get(url.clone())).await {
                rows.extend(policy_rows(&text, &url, name));
            }
        }
    }
    Ok(rows)
}

fn embedded_policy_rows(text: &str, base: &Url, name: &str) -> Vec<Policy> {
    static TITLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""aT":("(?:[^"\\]|\\.)*")"#).unwrap());
    static PUBLISHED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""aPd":"([0-9-]+)"#).unwrap());
    static ARTICLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""aU":"\{\\"common\\":\\"([^"\\]+)"#).unwrap());
    let titles: Vec<_> = TITLE.captures_iter(text).collect();
    titles
        .iter()
        .enumerate()
        .filter_map(|(index, capture)| {
            let start = capture.get(0)?.start();
            let end = titles
                .get(index + 1)
                .and_then(|capture| capture.get(0))
                .map_or(text.len(), |next| next.start());
            let block = &text[start..end];
            let title = clean(&serde_json::from_str::<String>(&capture[1]).ok()?);
            if title.is_empty() {
                return None;
            }
            let published = policy_date(&PUBLISHED.captures(block)?[1])?;
            let url = base.join(&ARTICLE.captures(block)?[1]).ok()?;
            host_is(&url, "ndcpa.gov.cn").then_some(Policy {
                department: name.into(),
                published,
                title,
                url: url.to_string(),
            })
        })
        .collect()
}

fn policy_subpages(text: &str, base: &Url, limit: usize) -> Vec<Url> {
    let doc = Html::parse_document(text);
    let mut seen = HashSet::new();
    let domain = base
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.");
    doc.select(&selector("a[href]"))
        .filter_map(|anchor| {
            let label = anchor.text().collect::<String>();
            if !["政策", "新闻", "要闻", "通知公告", "文件", "下一页"]
                .iter()
                .any(|word| label.trim().chars().count() <= 12 && label.contains(word))
            {
                return None;
            }
            let url = base.join(anchor.value().attr("href")?).ok()?;
            (url != *base
                && host_is(&url, domain)
                && web_url(url.as_str()).is_some()
                && seen.insert(url.clone()))
            .then_some(url)
        })
        .take(limit)
        .collect()
}

#[tauri::command]
pub(crate) async fn research_policies(
    department: String,
    keyword: String,
    refresh: bool,
    client: State<'_, Client>,
    state: State<'_, AppState>,
) -> Result<Feed<Policies>, String> {
    let path = state.database_path.clone();
    let aggregate = department.is_empty();
    let mut warnings = Vec::new();
    let mut fetched = Vec::new();
    if refresh {
        let search = !keyword.is_empty();
        let client = client.inner();
        let departments = DIRECTORY
            .departments
            .iter()
            .filter(|dept| {
                if aggregate {
                    !dept.listing.is_empty()
                } else {
                    dept.name == department
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        let timeout = Duration::from_secs(if aggregate { 9 } else { 22 });
        let mut tasks = stream::iter(departments.into_iter().map(|dept| async move {
            let result =
                tokio::time::timeout(timeout, fetch_policy(client, &dept, search && !aggregate))
                    .await;
            (dept.name, result)
        }))
        .buffer_unordered(12);
        while let Some((name, result)) = tasks.next().await {
            match result {
                Ok(Ok(mut rows)) if !rows.is_empty() => {
                    if aggregate && !search {
                        rows.sort_by(|a, b| b.published.cmp(&a.published));
                        rows.truncate(5);
                    }
                    fetched.append(&mut rows);
                }
                _ => warnings.push(name),
            }
        }
    }
    with_database(path, move |conn| {
        if !fetched.is_empty() {
            let tx = conn.transaction()?;
            for item in fetched { tx.execute("INSERT INTO research_policy VALUES (?1, ?2, ?3, ?4) ON CONFLICT(url) DO UPDATE SET published=excluded.published,title=excluded.title", params![item.url, item.department, item.published, item.title])?; }
            tx.commit()?;
        }
        let counts = conn.prepare("SELECT department, count(*) FROM research_policy GROUP BY department")?.query_map([], |row| Ok((row.get(0)?, row.get::<_, u32>(1)? as usize)))?.collect::<rusqlite::Result<_>>()?;
        let mut query = conn.prepare("SELECT department,published,title,url FROM research_policy WHERE (?1='' OR department=?1) AND (?2='' OR instr(title,?2)>0) ORDER BY published DESC, title, department, url LIMIT 500")?;
        let items = query.query_map(params![department, keyword.trim()], |row| Ok(Policy { department: row.get(0)?, published: row.get(1)?, title: row.get(2)?, url: row.get(3)? }))?;
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for item in items {
            let item = item?;
            let title: String = item.title.chars().filter(|ch| !ch.is_whitespace()).collect();
            if seen.insert(title) { rows.push(item); }
            if rows.len() == 200 { break; }
        }
        Ok(Feed::new(Policies { rows, warnings, counts }))
    }).await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DocumentKind {
    Notice,
    Stock,
    Industry,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    id: String,
    title: String,
    date: String,
    stocks: Vec<Instrument>,
    industry: String,
    category: String,
    rating: String,
    rating_change: String,
    institution_rating: String,
    institution: String,
    analyst: String,
    pdf: String,
    article: String,
}

async fn fetch_documents(client: &Client, kind: DocumentKind, code: &str) -> Result<Vec<Document>> {
    let today = today();
    let begin = (today - Days::new(if code.is_empty() { 30 } else { 370 })).to_string();
    let end = today.to_string();
    let referer = "https://data.eastmoney.com/report/stock.jshtml";
    let request = match kind {
        DocumentKind::Notice => client.get("https://np-anotice-stock.eastmoney.com/api/security/ann")
            .header("Referer", "https://data.eastmoney.com/notices/hsa/5.html")
            .query(&[("page_size", "50"), ("page_index", "1"), ("ann_type", "SHA,CYB,CSZA,BJA,INV"), ("client_source", "web"), ("f_node", "0"), ("stock_list", code)]),
        DocumentKind::Stock => client.post("https://reportapi.eastmoney.com/report/list2")
            .header("Referer", referer).header("Origin", "https://data.eastmoney.com")
            .json(&serde_json::json!({"code":code,"industryCode":"*","beginTime":begin,"endTime":end,"pageNo":1,"pageSize":50,"p":1,"pageNum":1,"pageNumber":1})),
        DocumentKind::Industry => client.get("https://reportapi.eastmoney.com/report/list")
            .header("Referer", referer).header("Origin", "https://data.eastmoney.com")
            .query(&[("industry", "*"), ("industryCode", code), ("beginTime", &begin), ("endTime", &end), ("pageNo", "1"), ("pageSize", "50"), ("p", "1"), ("pageNum", "1"), ("pageNumber", "1"), ("qType", "1")]),
    };
    let data = json(&body(request).await?)?;
    let rows = if matches!(kind, DocumentKind::Notice) {
        &data["data"]["list"]
    } else {
        &data["data"]
    };
    Ok(array(rows, "东方财富")?
        .iter()
        .filter_map(|row| parse_document(row, kind))
        .collect())
}

fn parse_document(row: &Value, kind: DocumentKind) -> Option<Document> {
    let notice = matches!(kind, DocumentKind::Notice);
    let id = string(&row[if notice { "art_code" } else { "infoCode" }]);
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return None;
    }
    let title = clean(&string(&row["title"]));
    let date = string(&row[if notice { "notice_date" } else { "publishDate" }]);
    let stocks = if notice {
        row["codes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|stock| mainland(&string(&stock["stock_code"])))
            .collect()
    } else if matches!(kind, DocumentKind::Stock) {
        mainland(&string(&row["stockCode"])).into_iter().collect()
    } else {
        vec![]
    };
    let category = row["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|column| string(&column["column_name"]))
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let rating_change = match string(&row["ratingChange"]).as_str() {
        "0" => "调高",
        "1" => "调低",
        "2" => "首次",
        "3" => "维持",
        "4" => "无变化",
        _ => "",
    };
    let prefix = if notice { "H2" } else { "H3" };
    let article = if matches!(kind, DocumentKind::Industry) {
        format!("https://data.eastmoney.com/report/zw_industry.jshtml?infocode={id}")
    } else {
        String::new()
    };
    Some(Document {
        pdf: format!("https://pdf.dfcfw.com/pdf/{prefix}_{id}_1.pdf"),
        article,
        id,
        title,
        date: date.split_whitespace().next().unwrap_or_default().into(),
        stocks,
        industry: string(&row["industryName"]),
        category,
        rating: string(&row["emRatingName"]),
        rating_change: rating_change.into(),
        institution_rating: string(&row["sRatingName"]),
        institution: string(&row["orgSName"]),
        analyst: string(&row["researcher"]),
    })
}

#[tauri::command]
pub(crate) async fn research_documents(
    kind: DocumentKind,
    query: String,
    watch_only: bool,
    client: State<'_, Client>,
    state: State<'_, AppState>,
) -> Result<Feed<Vec<Document>>, String> {
    let result = async {
        let query = query.trim();
        let industry = matches!(kind, DocumentKind::Industry);
        let stocks = if watch_only && !industry {
            with_database(state.database_path.clone(), |conn| watchlist::list(conn))
                .await
                .map_err(anyhow::Error::msg)?
                .into_iter()
                .filter_map(|item| item.instrument())
                .filter(|item| {
                    item.kind == "stock" && matches!(item.market.as_ref(), "SH" | "SZ" | "BJ")
                })
                .filter(|item| {
                    query.is_empty() || item.symbol.contains(query) || item.name.contains(query)
                })
                .map(|item| item.symbol.into_owned())
                .collect::<Vec<_>>()
        } else if !query.is_empty() && !industry {
            Instrument::search(query, 12)
                .into_iter()
                .filter(|item| {
                    item.kind == "stock" && matches!(item.market.as_ref(), "SH" | "SZ" | "BJ")
                })
                .map(|item| item.symbol.into_owned())
                .collect()
        } else {
            vec![String::new()]
        };
        let client = client.inner();
        let codes = if industry && !query.is_empty() {
            let data = json(
                &body(
                    client
                        .get("https://reportapi.eastmoney.com/report/bk")
                        .header(
                            "Referer",
                            "https://data.eastmoney.com/report/industry.jshtml",
                        )
                        .query(&[("cb", "data"), ("bkType", "016")]),
                )
                .await?,
            )?;
            array(&data["data"], "东方财富行业")?
                .iter()
                .filter(|row| {
                    ["bkName", "bkCode", "firstLetter"].iter().any(|key| {
                        string(&row[*key])
                            .to_lowercase()
                            .contains(&query.to_lowercase())
                    })
                })
                .map(|row| string(&row["bkCode"]))
                .filter(|code| !code.is_empty())
                .take(12)
                .collect()
        } else if matches!(kind, DocumentKind::Notice) {
            stocks.chunks(20).map(|chunk| chunk.join(",")).collect()
        } else {
            stocks
        };
        let mut jobs = stream::iter(
            codes
                .into_iter()
                .map(|code| async move { fetch_documents(client, kind, &code).await }),
        )
        .buffer_unordered(5);
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        while let Some(result) = jobs.next().await {
            rows.extend(
                result?
                    .into_iter()
                    .filter(|row| seen.insert(row.id.clone())),
            );
        }
        rows.sort_by(|a, b| b.date.cmp(&a.date).then(a.id.cmp(&b.id)));
        Ok(Feed::new(rows))
    }
    .await;
    result.map_err(|error: anyhow::Error| format!("{error:#}"))
}

fn article_url(url: &str, department: Option<&str>) -> Option<Url> {
    let url = web_url(url)?;
    let matches_source = match department {
        Some(name) => {
            let source = DIRECTORY
                .departments
                .iter()
                .find(|item| item.name == name)?;
            [&source.listing, &source.url].into_iter().any(|site| {
                web_url(site).is_some_and(|site| {
                    site.host_str()
                        .is_some_and(|domain| host_is(&url, domain.trim_start_matches("www.")))
                })
            })
        }
        None => host_is(&url, "eastmoney.com"),
    };
    matches_source.then_some(url)
}

#[tauri::command]
pub(crate) async fn research_article(
    url: String,
    department: Option<String>,
    client: State<'_, Client>,
) -> Result<String, String> {
    let url = article_url(&url, department.as_deref()).ok_or("此来源只提供原文外链")?;
    let result = async {
        let text = body(client.get(url.clone())).await?;
        let mut doc = Html::parse_document(&text);
        let nodes: Vec<_> = doc
            .select(&selector("script,style,noscript,iframe,nav"))
            .map(|node| node.id())
            .collect();
        for id in nodes {
            if let Some(mut node) = doc.tree.get_mut(id) {
                node.detach();
            }
        }
        for query in [
            "#UCAP-CONTENT",
            ".pages_content",
            ".TRS_Editor",
            ".article-content",
            ".ctx-content",
            ".report-content",
            "#zoom",
            "article",
            ".article",
            "#content",
            ".detail",
        ] {
            if let Some(node) = doc.select(&selector(query)).next() {
                let paragraphs: Vec<_> = node
                    .select(&selector("p,h2,h3,li"))
                    .map(|node| node.text().collect::<String>().trim().to_owned())
                    .filter(|line| !line.is_empty())
                    .collect();
                let text = if paragraphs.is_empty() {
                    node.text().collect::<String>().trim().to_owned()
                } else {
                    paragraphs.join("\n\n")
                };
                if text.chars().count() >= 30 {
                    return Ok(text.chars().take(16_000).collect());
                }
            }
        }
        bail!("来源页面未提供可读取的正文，请打开原文")
    }
    .await;
    result.map_err(|error: anyhow::Error| format!("{error:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_feed_times_original_links_stocks_and_text() {
        let cls = telegraphs(
            &serde_json::json!({"data":{"roll_data":[{
                "id":123,"ctime":1796000000,"title":"财经新闻","content":"<p>增长</p>","level":"A",
                "stock_list":[{"StockID":"sh600519"}],"subjects":[{"subject_name":"消费"}]
            }]}}),
            Source::Cls,
        )
        .unwrap();
        assert_eq!(cls[0].url, "https://www.cls.cn/telegraph/123");
        assert_eq!(cls[0].stocks[0].ts_code(), "600519.SH");
        assert_eq!(cls[0].sentiment, 1);
        assert!(cls[0].urgent);
        let sina = r#"try{callback({"result":{"data":{"feed":{"list":[{"id":1,"create_time":"2026-11-27 09:30:00","rich_text":"【标题】正文&nbsp;。","docurl":"https://finance.sina.cn/7x24/example.d.html","tag":[{"name":"焦点"}]}]}}}});}catch(e){};"#;
        let sina = telegraphs(&json(sina).unwrap(), Source::Sina).unwrap();
        assert_eq!(sina[0].title, "标题");
        assert!(sina[0].url.starts_with("https://finance.sina.cn/") && sina[0].urgent);
        let item = "<item><title><![CDATA[Markets & Finance]]></title><description><![CDATA[<p>Clean &amp; plain</p>]]></description><link>https://www.bloomberg.com/news/example</link><pubDate>Fri, 27 Nov 2026 01:30:00 GMT</pubDate></item>";
        let entries = rss(&format!("<rss><channel>{item}{item}</channel></rss>")).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "Clean & plain");
        assert_eq!(entries[0].published_at, sina[0].published_at);
    }

    #[test]
    fn policy_rows_keep_related_dated_articles_and_ignore_external_links() {
        let html = r#"<ul><li><a href="./t20261127_1.html">关于发布相关政策的通知</a>2026-11-27</li>
        <li><a href="https://example.com/t20261127_1.html">关于外部发布相关政策的通知</a>2026-11-27</li>
        <li><a href="./index.html">无法确定发布日期的站点导航</a></li></ul>"#;
        let rows = policy_rows(
            html,
            &Url::parse("https://test.gov.cn/list/").unwrap(),
            "部门",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].published, "2026-11-27");
        assert_eq!(rows[0].url, "https://test.gov.cn/list/t20261127_1.html");
        let ndcpa = r#"{"aT":"国家疾控局发布工作通知","aPd":"2026-11-27 15:01","aU":"{\"common\":\"/jbkzzx/example.html\"}"}"#;
        let rows = embedded_policy_rows(
            ndcpa,
            &Url::parse("https://www.ndcpa.gov.cn/jbkzzx/").unwrap(),
            "国家疾病预防控制局",
        );
        assert_eq!(rows[0].url, "https://www.ndcpa.gov.cn/jbkzzx/example.html");
    }

    #[test]
    fn policy_article_hosts_follow_the_selected_department_directory() {
        for (department, host) in [
            ("新华通讯社", "news.cn"),
            ("中国科学院", "cas.cn"),
            ("中国社会科学院", "cass.cn"),
            ("中国工程院", "cae.cn"),
        ] {
            assert!(
                article_url(
                    &format!("https://www.{host}/article.html"),
                    Some(department)
                )
                .is_some()
            );
            assert!(
                article_url(
                    &format!("https://{host}.example.com/article.html"),
                    Some(department)
                )
                .is_none()
            );
        }
        assert!(article_url("https://data.eastmoney.com/report/industry.html", None).is_some());
        assert!(article_url("https://www.news.cn/article.html", Some("中国科学院")).is_none());
    }

    #[tokio::test]
    #[ignore = "read-only live providers"]
    async fn live_phase4b_news() {
        let client = super::super::client().unwrap();
        let (cls, sina, rss) = tokio::join!(
            fetch_feed(&client, Source::Cls),
            fetch_feed(&client, Source::Sina),
            fetch_feed(&client, Source::Bloomberg)
        );
        for (source, result) in [("CLS", cls), ("Sina", sina), ("Bloomberg", rss)] {
            let rows = result.unwrap_or_else(|error| panic!("{source}: {error:#}"));
            assert!(!rows.is_empty(), "{source}");
            println!("{source}: {} entries", rows.len());
        }
    }

    #[tokio::test]
    #[ignore = "read-only live providers"]
    async fn live_phase4b_documents_and_policy() {
        let client = super::super::client().unwrap();
        let department = DIRECTORY
            .departments
            .iter()
            .find(|dept| dept.name == "国家统计局")
            .unwrap();
        let (notices, stock, industry, policies) = tokio::join!(
            fetch_documents(&client, DocumentKind::Notice, "002241"),
            fetch_documents(&client, DocumentKind::Stock, "002241"),
            fetch_documents(&client, DocumentKind::Industry, ""),
            fetch_policy(&client, department, false),
        );
        assert!(!notices.unwrap().is_empty());
        assert!(!stock.unwrap().is_empty());
        assert!(!industry.unwrap().is_empty());
        assert!(!policies.unwrap().is_empty());
    }
}
