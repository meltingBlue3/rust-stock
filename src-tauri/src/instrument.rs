use std::{collections::HashMap, sync::OnceLock};

use serde::Serialize;

const CN_A_SHARES_TSV: &str = include_str!("../data/cn_a_shares.tsv");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Instrument {
    pub market: &'static str,
    pub kind: &'static str,
    pub symbol: &'static str,
    pub name: &'static str,
    pub cnspell: &'static str,
    pub industry: &'static str,
}

pub const SAMPLE: Instrument = Instrument {
    market: "SZ",
    kind: "stock",
    symbol: "002241",
    name: "歌尔股份",
    cnspell: "gegf",
    industry: "元器件",
};

struct InstrumentIndex {
    all: Vec<Instrument>,
    by_ts_code: HashMap<String, usize>,
    by_symbol: HashMap<&'static str, usize>,
    by_name_lower: HashMap<String, usize>,
    by_cnspell: HashMap<&'static str, Vec<usize>>,
}

static INDEX: OnceLock<InstrumentIndex> = OnceLock::new();

fn index() -> &'static InstrumentIndex {
    INDEX.get_or_init(|| {
        let mut all = Vec::with_capacity(5200);
        let mut by_ts_code = HashMap::with_capacity(5200);
        let mut by_symbol = HashMap::with_capacity(5200);
        let mut by_name_lower = HashMap::with_capacity(5200);
        let mut by_cnspell: HashMap<&'static str, Vec<usize>> = HashMap::with_capacity(4800);

        for line in CN_A_SHARES_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let Some(market) = parts.next() else {
                continue;
            };
            let Some(symbol) = parts.next() else {
                continue;
            };
            let Some(name) = parts.next() else {
                continue;
            };
            let cnspell = parts.next().unwrap_or("");
            let industry = parts.next().unwrap_or("");

            if !matches!(market, "SH" | "SZ") || symbol.len() != 6 || name.is_empty() {
                continue;
            }

            let idx = all.len();
            let item = Instrument {
                market,
                kind: "stock",
                symbol,
                name,
                cnspell,
                industry,
            };
            all.push(item);
            by_ts_code.insert(format!("{symbol}.{market}"), idx);
            by_symbol.entry(symbol).or_insert(idx);
            by_name_lower.entry(name.to_lowercase()).or_insert(idx);
            if !cnspell.is_empty() {
                by_cnspell.entry(cnspell).or_default().push(idx);
            }
        }

        InstrumentIndex {
            all,
            by_ts_code,
            by_symbol,
            by_name_lower,
            by_cnspell,
        }
    })
}

fn is_unsupported_market_alias(upper: &str) -> bool {
    if let Some((_, suffix)) = upper.rsplit_once('.')
        && matches!(suffix, "BJ" | "HK" | "US" | "CSI" | "BK")
    {
        return true;
    }
    upper.starts_with("BJ")
        || upper.starts_with("HK")
        || upper.starts_with("R_HK")
        || upper.starts_with("US")
        || upper.starts_with("GB_")
        || upper.starts_with("BN:")
        || upper.starts_with("BT:")
        || upper.starts_with("OK:")
        || upper.starts_with("100.")
}

impl Instrument {
    pub fn ts_code(self) -> String {
        format!("{}.{}", self.symbol, self.market)
    }

    pub fn tencent_code(self) -> String {
        format!("{}{}", self.market.to_ascii_lowercase(), self.symbol)
    }

    pub fn sina_code(self) -> String {
        self.tencent_code()
    }

    pub fn eastmoney_secid(self) -> String {
        let prefix = if self.market == "SH" { "1" } else { "0" };
        format!("{prefix}.{}", self.symbol)
    }

    pub fn storage_key(self) -> String {
        format!("{}:{}:{}", self.market, self.kind, self.symbol)
    }

    pub fn total_count() -> usize {
        index().all.len()
    }

    pub fn from_parts(market: &str, symbol: &str) -> Option<Self> {
        let m = market.trim().to_ascii_uppercase();
        let m = if m == "SS" { "SH" } else { m.as_str() };
        let sym = symbol.trim();
        let ts = format!("{sym}.{m}");
        let idx = index();
        idx.by_ts_code.get(&ts).map(|&i| idx.all[i])
    }

    pub fn lookup(input: &str) -> Result<Self, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("请输入沪深 A 股代码、名称或拼音简称。".to_string());
        }

        let upper = trimmed.to_ascii_uppercase();
        if is_unsupported_market_alias(&upper) {
            return Err(format!(
                "当前版本仅支持沪深 A 股（.SH / .SZ），暂不支持「{trimmed}」。"
            ));
        }

        let idx = index();

        // 1. Canonical suffix form: 002241.SZ / 600519.SH / 600519.SS
        if let Some((sym, mkt)) = upper.split_once('.') {
            let norm_mkt = if mkt == "SS" { "SH" } else { mkt };
            if matches!(norm_mkt, "SH" | "SZ") {
                let ts = format!("{sym}.{norm_mkt}");
                if let Some(&pos) = idx.by_ts_code.get(&ts) {
                    return Ok(idx.all[pos]);
                }
            }
        }

        // 2. Prefix form: sz002241 / sh600519
        if upper.len() == 8 && (upper.starts_with("SH") || upper.starts_with("SZ")) {
            let mkt = &upper[..2];
            let sym = &upper[2..];
            let ts = format!("{sym}.{mkt}");
            if let Some(&pos) = idx.by_ts_code.get(&ts) {
                return Ok(idx.all[pos]);
            }
        }

        // 3. Pure 6-digit symbol preserving leading zeros: 000001 / 002241 / 600519
        if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(&pos) = idx.by_symbol.get(trimmed) {
                return Ok(idx.all[pos]);
            }
            return Err(format!("未找到代码为「{trimmed}」的沪深 A 股标的。"));
        }

        // 4. Exact stock name (case-insensitive for mixed ASCII names like TCL科技)
        let lower = trimmed.to_lowercase();
        if let Some(&pos) = idx.by_name_lower.get(&lower) {
            return Ok(idx.all[pos]);
        }

        // 5. Exact pinyin initials (cnspell): resolves deterministically to the
        // lowest symbol (matching legacy `gegf` -> `002241.SZ`), while `search`
        // exposes all matching candidates for interactive selection.
        if trimmed.is_ascii()
            && let Some(matches) = idx.by_cnspell.get(lower.as_str())
            && !matches.is_empty()
        {
            let best = matches
                .iter()
                .map(|&i| idx.all[i])
                .min_by(|a, b| a.symbol.cmp(b.symbol).then_with(|| a.market.cmp(b.market)))
                .unwrap();
            return Ok(best);
        }

        Err(format!(
            "未找到沪深 A 股「{trimmed}」，请输入 6 位代码（如 002241.SZ / 600519.SH）、名称或拼音简称。"
        ))
    }

    pub fn search(query: &str, limit: usize) -> Vec<Self> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let max_results = limit.clamp(1, 50);
        let q_lower = trimmed.to_lowercase();
        let q_upper = trimmed.to_ascii_uppercase();
        let is_ascii = trimmed.is_ascii();
        let idx = index();

        let mut scored: Vec<(u8, Instrument)> = Vec::new();

        for &item in &idx.all {
            let score = if is_ascii {
                let ts_upper = format!("{}.{}", item.symbol, item.market);
                let tx_lower = format!("{}{}", item.market.to_ascii_lowercase(), item.symbol);
                if item.symbol == trimmed || ts_upper == q_upper || tx_lower == q_lower {
                    Some(0)
                } else if item.name.eq_ignore_ascii_case(trimmed) {
                    Some(1)
                } else if item.cnspell == q_lower {
                    Some(2)
                } else if item.symbol.starts_with(trimmed)
                    || ts_upper.starts_with(&q_upper)
                    || tx_lower.starts_with(&q_lower)
                {
                    Some(3)
                } else if item.cnspell.starts_with(&q_lower) {
                    Some(5)
                } else if item.symbol.contains(trimmed) {
                    Some(6)
                } else if item.name.to_lowercase().contains(&q_lower) {
                    Some(7)
                } else if item.cnspell.contains(&q_lower) {
                    Some(8)
                } else {
                    None
                }
            } else {
                let name_lower = item.name.to_lowercase();
                if name_lower == q_lower {
                    Some(1)
                } else if name_lower.starts_with(&q_lower) {
                    Some(4)
                } else if name_lower.contains(&q_lower) {
                    Some(7)
                } else {
                    None
                }
            };

            if let Some(rank) = score {
                scored.push((rank, item));
            }
        }

        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.symbol.cmp(b.1.symbol))
                .then_with(|| a.1.market.cmp(b.1.market))
        });
        scored.truncate(max_results);
        scored.into_iter().map(|(_, item)| item).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_full_sh_sz_index_preserving_leading_zeros() {
        assert!(Instrument::total_count() > 5000);

        // Leading-zero SZ stocks
        let pab = Instrument::lookup("000001").unwrap();
        assert_eq!(pab.symbol, "000001");
        assert_eq!(pab.market, "SZ");
        assert_eq!(pab.name, "平安银行");
        assert_eq!(pab.ts_code(), "000001.SZ");
        assert_eq!(pab.tencent_code(), "sz000001");
        assert_eq!(pab.eastmoney_secid(), "0.000001");

        // Goertek aliases
        for alias in [
            "002241.SZ",
            "sz002241",
            "SZ002241",
            "002241",
            "歌尔股份",
            "gegf",
        ] {
            let item = Instrument::lookup(alias).unwrap();
            assert_eq!(item.symbol, "002241");
            assert_eq!(item.market, "SZ");
            assert_eq!(item.name, "歌尔股份");
        }

        // Moutai SH aliases including .SS
        for alias in [
            "600519.SH",
            "600519.SS",
            "sh600519",
            "600519",
            "贵州茅台",
            "gzmt",
        ] {
            let item = Instrument::lookup(alias).unwrap();
            assert_eq!(item.symbol, "600519");
            assert_eq!(item.market, "SH");
            assert_eq!(item.name, "贵州茅台");
            assert_eq!(item.eastmoney_secid(), "1.600519");
        }

        // Rejects non-SH/SZ markets clearly
        let hk_err = Instrument::lookup("00700.HK").unwrap_err();
        assert!(hk_err.contains("沪深 A 股"));
        let bj_err = Instrument::lookup("830799.BJ").unwrap_err();
        assert!(bj_err.contains("沪深 A 股"));
        let wrong_mkt = Instrument::lookup("002241.SH").unwrap_err();
        assert!(wrong_mkt.contains("未找到"));
    }

    #[test]
    fn searches_by_code_name_and_pinyin_with_ranking() {
        let by_code = Instrument::search("000001", 10);
        assert!(!by_code.is_empty());
        assert_eq!(by_code[0].ts_code(), "000001.SZ");
        assert_eq!(by_code[0].name, "平安银行");

        let by_pinyin = Instrument::search("gzmt", 10);
        assert!(!by_pinyin.is_empty());
        assert_eq!(by_pinyin[0].ts_code(), "600519.SH");

        let by_name = Instrument::search("宁德时代", 10);
        assert!(!by_name.is_empty());
        assert_eq!(by_name[0].ts_code(), "300750.SZ");

        // Ambiguous cnspell returns all candidates in search and resolves deterministically in lookup
        let gegf = Instrument::search("gegf", 10);
        assert!(gegf.len() >= 2);
        assert_eq!(gegf[0].ts_code(), "002241.SZ");
        assert_eq!(Instrument::lookup("gegf").unwrap().ts_code(), "002241.SZ");

        let bggf = Instrument::search("bggf", 10);
        assert!(bggf.len() >= 2);
        assert_eq!(Instrument::lookup("bggf").unwrap().ts_code(), "600010.SH");

        // Empty query returns empty list
        assert!(Instrument::search("   ", 10).is_empty());
    }
}
