use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

use serde::Serialize;

const CN_A_SHARES_TSV: &str = include_str!("../data/cn_a_shares.tsv");
const BJ_STOCKS_TSV: &str = include_str!("../data/bj_stocks.tsv");
const HK_STOCKS_TSV: &str = include_str!("../data/hk_stocks.tsv");
const US_STOCKS_TSV: &str = include_str!("../data/us_stocks.tsv");
const INDICES_ETFS_TSV: &str = include_str!("../data/indices_etfs.tsv");

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Instrument {
    pub market: Cow<'static, str>,
    pub kind: Cow<'static, str>,
    pub symbol: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub cnspell: Cow<'static, str>,
    pub industry: Cow<'static, str>,
    pub currency: &'static str,
    pub price_decimals: u8,
    pub volume_unit: &'static str,
    pub timezone: &'static str,
}

pub const SAMPLE: Instrument = Instrument {
    market: Cow::Borrowed("SZ"),
    kind: Cow::Borrowed("stock"),
    symbol: Cow::Borrowed("002241"),
    name: Cow::Borrowed("歌尔股份"),
    cnspell: Cow::Borrowed("gegf"),
    industry: Cow::Borrowed("元器件"),
    currency: "CNY",
    price_decimals: 2,
    volume_unit: "手",
    timezone: "Asia/Shanghai",
};

struct InstrumentIndex {
    all: Vec<Instrument>,
    by_storage_key: HashMap<String, usize>,
    by_ts_code: HashMap<String, usize>,
    /// Bare numeric/ticker symbol -> all matching indices (e.g. `000001` maps to both
    /// `SZ:stock:000001` and `SH:index:000001`).
    by_symbol: HashMap<String, Vec<usize>>,
    by_name_lower: HashMap<String, Vec<usize>>,
    by_cnspell: HashMap<String, Vec<usize>>,
}

static INDEX: OnceLock<InstrumentIndex> = OnceLock::new();

pub fn currency_for(market: &str, kind: &str) -> &'static str {
    if kind == "index" {
        return "";
    }
    match market {
        "SH" | "SZ" | "BJ" => "CNY",
        "HK" => "HKD",
        "US" => "USD",
        _ => "",
    }
}

pub fn default_price_decimals(market: &str, kind: &str) -> u8 {
    match (market, kind) {
        (_, "etf") => 3,
        _ => 2,
    }
}

pub fn volume_unit_for(market: &str, kind: &str) -> &'static str {
    if market == "GLOBAL" {
        return "";
    }
    match (market, kind) {
        ("HK" | "US", _) => "股",
        _ => "手",
    }
}

pub fn timezone_for(market: &str, symbol: &str) -> &'static str {
    match market {
        "SH" | "SZ" | "BJ" | "CSI" => "Asia/Shanghai",
        "HK" => "Asia/Hong_Kong",
        "US" => "America/New_York",
        "GLOBAL" => match symbol.to_ascii_uppercase().as_str() {
            "100.HSI" | "100.HSTECH" | "100.HSCEI" => "Asia/Hong_Kong",
            "100.DJIA" | "100.SPX" | "100.NDX" | "100.IXIC" => "America/New_York",
            "100.N225" => "Asia/Tokyo",
            "100.KS11" => "Asia/Seoul",
            "100.FTSE" => "Europe/London",
            "100.GDAXI" => "Europe/Berlin",
            "100.FCHI" => "Europe/Paris",
            _ => "UTC",
        },
        _ => "Asia/Shanghai",
    }
}

pub fn is_on_exchange_fund_code(symbol: &str) -> bool {
    on_exchange_fund_market(symbol).is_some()
}

pub fn on_exchange_fund_market(symbol: &str) -> Option<&'static str> {
    if symbol.len() != 6 || !symbol.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match &symbol[..2] {
        "50" | "51" | "52" | "53" | "56" | "58" => Some("SH"),
        "55" if symbol.starts_with("551") => Some("SH"),
        "15" | "16" => Some("SZ"),
        _ => None,
    }
}

pub fn is_bj_stock_code(symbol: &str) -> bool {
    if symbol.len() != 6 || !symbol.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if symbol.starts_with("899") {
        return false;
    }
    symbol.starts_with('4') || symbol.starts_with('8') || symbol.starts_with("92")
}

pub fn is_bj_index_code(symbol: &str) -> bool {
    symbol.len() == 6 && symbol.starts_with("899") && symbol.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_global_index_code(upper: &str) -> bool {
    let Some(suffix) = upper.strip_prefix("100.") else {
        return false;
    };
    !suffix.is_empty()
        && suffix.bytes().any(|b| b.is_ascii_alphabetic())
        && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn pad_hk_symbol(digits: &str) -> Option<String> {
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("{digits:0>5}"))
}

fn make_static_instrument(
    market: &'static str,
    kind: &'static str,
    symbol: &'static str,
    name: &'static str,
    cnspell: &'static str,
    industry: &'static str,
) -> Instrument {
    Instrument {
        market: Cow::Borrowed(market),
        kind: Cow::Borrowed(kind),
        symbol: Cow::Borrowed(symbol),
        name: Cow::Borrowed(name),
        cnspell: Cow::Borrowed(cnspell),
        industry: Cow::Borrowed(industry),
        currency: currency_for(market, kind),
        price_decimals: default_price_decimals(market, kind),
        volume_unit: volume_unit_for(market, kind),
        timezone: timezone_for(market, symbol),
    }
}

fn make_dynamic_instrument(
    market: &'static str,
    kind: &'static str,
    symbol: String,
    name: String,
    industry: &'static str,
) -> Instrument {
    let tz = timezone_for(market, &symbol);
    Instrument {
        market: Cow::Borrowed(market),
        kind: Cow::Borrowed(kind),
        symbol: Cow::Owned(symbol),
        name: Cow::Owned(name),
        cnspell: Cow::Borrowed(""),
        industry: Cow::Borrowed(industry),
        currency: currency_for(market, kind),
        price_decimals: default_price_decimals(market, kind),
        volume_unit: volume_unit_for(market, kind),
        timezone: tz,
    }
}

fn kind_priority(kind: &str) -> u8 {
    match kind {
        "stock" => 0,
        "etf" => 1,
        "index" => 2,
        _ => 3,
    }
}

fn market_priority(market: &str) -> u8 {
    match market {
        "SH" | "SZ" => 0,
        "BJ" => 1,
        "HK" => 2,
        "US" => 3,
        "CSI" => 4,
        "GLOBAL" => 5,
        _ => 6,
    }
}

fn index() -> &'static InstrumentIndex {
    INDEX.get_or_init(|| {
        let mut all = Vec::with_capacity(25_000);
        let mut by_storage_key = HashMap::with_capacity(25_000);
        let mut by_ts_code = HashMap::with_capacity(25_000);
        let mut by_symbol: HashMap<String, Vec<usize>> = HashMap::with_capacity(25_000);
        let mut by_name_lower: HashMap<String, Vec<usize>> = HashMap::with_capacity(25_000);
        let mut by_cnspell: HashMap<String, Vec<usize>> = HashMap::with_capacity(12_000);

        let mut push_item = |item: Instrument| {
            let storage_key = item.storage_key();
            if by_storage_key.contains_key(&storage_key) {
                return;
            }
            let ts_code = item.ts_code();
            let idx = all.len();
            let sym_upper = item.symbol.to_ascii_uppercase();
            let name_lower = item.name.to_lowercase();
            let spell_lower = item.cnspell.to_lowercase();

            all.push(item);
            by_storage_key.insert(storage_key, idx);
            by_ts_code.entry(ts_code).or_insert(idx);
            by_symbol.entry(sym_upper).or_default().push(idx);
            by_name_lower.entry(name_lower).or_default().push(idx);
            if !spell_lower.is_empty() {
                by_cnspell.entry(spell_lower).or_default().push(idx);
            }
        };

        // 1. SH/SZ A-shares (5,151)
        for line in CN_A_SHARES_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(market), Some(symbol), Some(name)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let cnspell = parts.next().unwrap_or("");
            let industry = parts.next().unwrap_or("");
            if !matches!(market, "SH" | "SZ") || symbol.len() != 6 || name.is_empty() {
                continue;
            }
            push_item(make_static_instrument(
                market, "stock", symbol, name, cnspell, industry,
            ));
        }

        // 2. BJ stocks (267)
        for line in BJ_STOCKS_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(market), Some(symbol), Some(name)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let cnspell = parts.next().unwrap_or("");
            let industry = parts.next().unwrap_or("");
            if market != "BJ" || symbol.len() != 6 || name.is_empty() {
                continue;
            }
            push_item(make_static_instrument(
                "BJ", "stock", symbol, name, cnspell, industry,
            ));
        }

        // 3. Indices (SH/SZ/BJ/CSI/GLOBAL) & On-exchange ETFs/LOFs
        for line in INDICES_ETFS_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(market), Some(kind), Some(symbol), Some(name)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let cnspell = parts.next().unwrap_or("");
            let industry = parts.next().unwrap_or("");
            if !matches!(market, "SH" | "SZ" | "BJ" | "CSI" | "GLOBAL")
                || !matches!(kind, "index" | "etf")
                || symbol.is_empty()
                || name.is_empty()
            {
                continue;
            }
            push_item(make_static_instrument(
                market, kind, symbol, name, cnspell, industry,
            ));
        }

        // 4. HK stocks (4,420)
        for line in HK_STOCKS_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(market), Some(symbol), Some(name)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let ename = parts.next().unwrap_or("");
            if market != "HK" || symbol.is_empty() || name.is_empty() {
                continue;
            }
            push_item(make_static_instrument(
                "HK", "stock", symbol, name, ename, "港股",
            ));
        }

        // 5. US stocks
        for line in US_STOCKS_TSV.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(market), Some(symbol), Some(name)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let ename = parts.next().unwrap_or("");
            let exchange = parts.next().unwrap_or("");
            if market != "US" || symbol.is_empty() || name.is_empty() {
                continue;
            }
            let industry = if exchange.is_empty() {
                "美股"
            } else {
                exchange
            };
            push_item(make_static_instrument(
                "US", "stock", symbol, name, ename, industry,
            ));
        }

        InstrumentIndex {
            all,
            by_storage_key,
            by_ts_code,
            by_symbol,
            by_name_lower,
            by_cnspell,
        }
    })
}

fn is_future_phase_alias(upper: &str) -> Option<&'static str> {
    if upper.starts_with("BN:") || upper.starts_with("BT:") || upper.starts_with("OK:") {
        return Some("加密合约与永续衍生品将在 Phase 5 接入");
    }
    if upper.ends_with(".BK") {
        return Some("板块指数将在 Phase 4 接入");
    }
    None
}

fn resolve_explicit_market_symbol(market: &str, symbol: &str) -> Option<Instrument> {
    let idx = index();
    let norm_mkt = if market == "SS" { "SH" } else { market };

    let norm_sym = if norm_mkt == "HK" {
        pad_hk_symbol(symbol)?
    } else {
        symbol.to_ascii_uppercase()
    };

    let ts = if norm_mkt == "GLOBAL" {
        norm_sym.clone()
    } else {
        format!("{norm_sym}.{norm_mkt}")
    };

    if let Some(&pos) = idx.by_ts_code.get(&ts) {
        return Some(idx.all[pos].clone());
    }

    // Dynamic fallback ONLY for valid market/prefix combinations so wrong-market
    // lookups like `002241.SH` or `600519.SZ` are still strictly rejected.
    match norm_mkt {
        "SH" if on_exchange_fund_market(&norm_sym) == Some("SH") => {
            let name = format!("场内基金 {norm_sym}");
            Some(make_dynamic_instrument(
                "SH",
                "etf",
                norm_sym,
                name,
                "场内ETF/LOF",
            ))
        }
        "SZ" if on_exchange_fund_market(&norm_sym) == Some("SZ") => {
            let name = format!("场内基金 {norm_sym}");
            Some(make_dynamic_instrument(
                "SZ",
                "etf",
                norm_sym,
                name,
                "场内ETF/LOF",
            ))
        }
        "SH" | "SZ" if norm_sym.len() == 6 && norm_sym.bytes().all(|b| b.is_ascii_digit()) => {
            // Live lists can contain listings newer than the installed instrument catalog.
            let (market, currency) = match (norm_mkt, &norm_sym[..3]) {
                ("SH", "600" | "601" | "603" | "605" | "688" | "689") => ("SH", "CNY"),
                ("SZ", "000" | "001" | "002" | "003" | "300" | "301" | "302") => ("SZ", "CNY"),
                ("SH", "900") => ("SH", "USD"),
                ("SZ", "200") => ("SZ", "HKD"),
                _ => return None,
            };
            let name = format!("{market} {norm_sym}");
            let mut instrument = make_dynamic_instrument(market, "stock", norm_sym, name, "");
            instrument.currency = currency;
            if currency != "CNY" {
                instrument.price_decimals = 3;
            }
            Some(instrument)
        }
        "BJ" if is_bj_stock_code(&norm_sym) => {
            let name = format!("北交所 {norm_sym}");
            Some(make_dynamic_instrument(
                "BJ",
                "stock",
                norm_sym,
                name,
                "北交所",
            ))
        }
        "BJ" if is_bj_index_code(&norm_sym) => {
            let name = format!("北证指数 {norm_sym}");
            Some(make_dynamic_instrument(
                "BJ",
                "index",
                norm_sym,
                name,
                "北交所指数",
            ))
        }
        "CSI" if norm_sym.len() == 6 && norm_sym.bytes().all(|b| b.is_ascii_digit()) => {
            let name = format!("中证指数 {norm_sym}");
            Some(make_dynamic_instrument(
                "CSI",
                "index",
                norm_sym,
                name,
                "中证指数",
            ))
        }
        "GLOBAL" if is_global_index_code(&norm_sym) => {
            let name = format!("海外指数 {norm_sym}");
            Some(make_dynamic_instrument(
                "GLOBAL",
                "index",
                norm_sym,
                name,
                "海外指数",
            ))
        }
        _ => None,
    }
}

fn best_candidate(idx: &InstrumentIndex, positions: &[usize]) -> Instrument {
    let best_pos = *positions
        .iter()
        .min_by(|&&a, &&b| {
            let ia = &idx.all[a];
            let ib = &idx.all[b];
            kind_priority(&ia.kind)
                .cmp(&kind_priority(&ib.kind))
                .then_with(|| market_priority(&ia.market).cmp(&market_priority(&ib.market)))
                .then_with(|| ia.symbol.cmp(&ib.symbol))
                .then_with(|| ia.market.cmp(&ib.market))
        })
        .expect("positions must be non-empty");
    idx.all[best_pos].clone()
}

impl Instrument {
    pub fn ts_code(&self) -> String {
        if self.market == "GLOBAL" {
            self.symbol.to_string()
        } else {
            format!("{}.{}", self.symbol, self.market)
        }
    }

    /// Code sent to Tencent `qt.gtimg.cn` (`sh/sz/bj` or `r_hk` or supported global index qtcode).
    /// Returns `None` for US stocks and CSI indices which must NEVER hit Tencent stock quotes.
    pub fn tencent_code(&self) -> Option<String> {
        match self.market.as_ref() {
            "SH" | "SZ" | "BJ" => Some(format!(
                "{}{}",
                self.market.to_ascii_lowercase(),
                self.symbol
            )),
            "HK" => Some(format!("r_hk{}", self.symbol)),
            "GLOBAL" => match self.symbol.to_ascii_uppercase().as_str() {
                "100.HSI" => Some("r_hkHSI".to_string()),
                "100.HSTECH" => Some("r_hkHSTECH".to_string()),
                "100.HSCEI" => Some("r_hkHSCEI".to_string()),
                "100.DJIA" => Some("usDJI".to_string()),
                "100.SPX" => Some("usINX".to_string()),
                "100.NDX" => Some("usNDX".to_string()),
                "100.IXIC" => Some("usIXIC".to_string()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Code sent to Tencent A-share daily K-line (`sh/sz/bj`).
    pub fn tencent_kline_code(&self) -> Option<String> {
        match self.market.as_ref() {
            "SH" | "SZ" | "BJ" => Some(format!(
                "{}{}",
                self.market.to_ascii_lowercase(),
                self.symbol
            )),
            _ => None,
        }
    }

    /// Code sent to Sina `hq.sinajs.cn` (`sh/sz/bj` for A-shares, `gb_<sym>` for US stocks).
    pub fn sina_code(&self) -> Option<String> {
        match self.market.as_ref() {
            "SH" | "SZ" | "BJ" => Some(format!(
                "{}{}",
                self.market.to_ascii_lowercase(),
                self.symbol
            )),
            "US" => Some(format!("gb_{}", self.symbol.to_ascii_lowercase())),
            _ => None,
        }
    }

    /// Code used in Tencent `indexRankDetail2` global index ranking response.
    pub fn global_rank_code(&self) -> Option<&'static str> {
        if self.market != "GLOBAL" {
            return None;
        }
        match self.symbol.to_ascii_uppercase().as_str() {
            "100.DJIA" => Some("DJI"),
            "100.IXIC" => Some("IXIC"),
            "100.SPX" => Some("INX"),
            "100.HSI" => Some("HSI"),
            "100.N225" => Some("N225"),
            "100.KS11" => Some("KS11"),
            "100.FTSE" => Some("UKX"),
            "100.GDAXI" => Some("DAX30"),
            "100.FCHI" => Some("FCHI"),
            _ => None,
        }
    }

    pub fn eastmoney_secid(&self) -> String {
        match self.market.as_ref() {
            "SH" => format!("1.{}", self.symbol),
            "SZ" | "BJ" => format!("0.{}", self.symbol),
            "HK" => format!("128.{}", self.symbol),
            "CSI" => format!("90.{}", self.symbol),
            "GLOBAL" => self.symbol.to_string(),
            "US" => format!("105.{}", self.symbol),
            _ => format!("0.{}", self.symbol),
        }
    }

    /// Candidate EastMoney `secid` values. US equities live across market codes `105` (NASDAQ),
    /// `106` (NYSE), and `107` (AMEX/ETF), so EastMoney probes them sequentially on clean `NoData`.
    pub fn eastmoney_secid_candidates(&self) -> Vec<String> {
        if self.market == "US" {
            vec![
                format!("105.{}", self.symbol),
                format!("106.{}", self.symbol),
                format!("107.{}", self.symbol),
            ]
        } else {
            vec![self.eastmoney_secid()]
        }
    }

    /// TDX Extended Market (`ExKLine2`, `0x2489`) category code:
    /// - HK: `48` for GEM (`08*`), `31` for main board
    /// - US: `74`
    /// - CSI index: `62`
    ///
    /// Returns `None` for A-shares (`SH`/`SZ`/`BJ`) and Global indices (`100.*`).
    pub fn tdx_mac_ex_category(&self) -> Option<u8> {
        match self.market.as_ref() {
            "HK" => {
                if self.symbol.starts_with("08") {
                    Some(48)
                } else {
                    Some(31)
                }
            }
            "US" => Some(74),
            "CSI" => Some(62),
            _ => None,
        }
    }

    /// Physical market guard: ONLY SH/SZ/BJ may enter the A-share MAC main / Sina / Tencent / TDX-std K-line chain.
    /// HK, US, CSI, and GLOBAL are strictly isolated from MAC main so 02202.HK can never collide with 002202.SZ
    /// and 100.DJIA can never fall into default MarketSH.
    pub fn supports_a_share_kline(&self) -> bool {
        matches!(self.market.as_ref(), "SH" | "SZ" | "BJ")
    }

    /// Returns `true` for HK, US, and CSI instruments routed through TDX MAC Ex (`ExKLine2`).
    pub fn is_tdx_mac_ex_market(&self) -> bool {
        self.tdx_mac_ex_category().is_some()
    }

    /// Returns `true` for overseas global indices (`100.*`) routed directly to EastMoney.
    pub fn is_global_index(&self) -> bool {
        self.market == "GLOBAL"
    }

    /// Only SH/SZ/BJ stocks and on-exchange ETFs/LOFs expose 5-level A-share order books on Tencent quotes.
    pub fn has_orderbook(&self) -> bool {
        matches!(self.market.as_ref(), "SH" | "SZ" | "BJ")
            && matches!(self.kind.as_ref(), "stock" | "etf")
    }

    pub fn storage_key(&self) -> String {
        format!("{}:{}:{}", self.market, self.kind, self.symbol)
    }

    pub fn total_count() -> usize {
        index().all.len()
    }

    pub fn count_by_market(market: &str) -> usize {
        index()
            .all
            .iter()
            .filter(|item| item.market.eq_ignore_ascii_case(market))
            .count()
    }

    pub fn from_key(market: &str, kind: &str, symbol: &str) -> Option<Self> {
        let m_upper = market.trim().to_ascii_uppercase();
        let norm_mkt = if m_upper == "SS" {
            "SH"
        } else {
            m_upper.as_str()
        };
        let norm_kind = kind.trim().to_ascii_lowercase();
        let raw_sym = symbol.trim();
        let norm_sym = if norm_mkt == "HK" {
            pad_hk_symbol(raw_sym)?
        } else {
            raw_sym.to_ascii_uppercase()
        };

        let key = format!("{norm_mkt}:{norm_kind}:{norm_sym}");
        let idx = index();
        if let Some(&pos) = idx.by_storage_key.get(&key) {
            return Some(idx.all[pos].clone());
        }
        resolve_explicit_market_symbol(norm_mkt, &norm_sym)
            .filter(|inst| inst.kind.as_ref() == norm_kind)
    }

    pub fn from_parts(market: &str, symbol: &str) -> Option<Self> {
        let m_upper = market.trim().to_ascii_uppercase();
        let norm_mkt = if m_upper == "SS" {
            "SH"
        } else {
            m_upper.as_str()
        };
        resolve_explicit_market_symbol(norm_mkt, symbol.trim())
    }

    pub fn lookup(input: &str) -> Result<Self, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("请输入股票、指数或 ETF 代码、名称或拼音简称。".to_string());
        }

        let upper = trimmed.to_ascii_uppercase();
        if let Some(reason) = is_future_phase_alias(&upper) {
            return Err(format!("暂不支持「{trimmed}」（{reason}）。"));
        }

        let idx = index();

        // 0. Canonical composite storage key: `MARKET:kind:SYMBOL` (e.g. `SH:index:000001`, `HK:stock:02202`)
        if let Some((mkt, rest)) = trimmed.split_once(':')
            && let Some((kind, sym)) = rest.split_once(':')
            && let Some(found) = Self::from_key(mkt, kind, sym)
        {
            return Ok(found);
        }

        // 1. Global index form: `100.NDX`, `100.HSI`, `100.DJIA`, `100.KS11`
        if is_global_index_code(&upper)
            && let Some(found) = resolve_explicit_market_symbol("GLOBAL", &upper)
        {
            return Ok(found);
        }

        // 2. Canonical suffix form: `002241.SZ`, `600519.SH`, `600519.SS`, `920799.BJ`,
        //    `00700.HK`, `02202.HK`, `AAPL.US`, `BRK.B.US`, `000001.SH`, `510300.SH`, `930599.CSI`
        if let Some((sym, mkt)) = upper.rsplit_once('.')
            && matches!(mkt, "SH" | "SS" | "SZ" | "BJ" | "HK" | "US" | "CSI")
            && !sym.is_empty()
        {
            if let Some(found) = resolve_explicit_market_symbol(mkt, sym) {
                return Ok(found);
            }
            return Err(format!("未找到代码为「{trimmed}」的标的。"));
        }

        // 3. Explicit prefix forms: `r_hk00700`, `hk00700`, `gb_aapl`, `usAAPL`, `sh000001`, `sz002241`, `bj920799`
        if let Some(rest) = upper
            .strip_prefix("R_HK")
            .or_else(|| upper.strip_prefix("HK"))
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
        {
            if let Some(found) = resolve_explicit_market_symbol("HK", rest) {
                return Ok(found);
            }
            return Err(format!("未找到港股代码「{trimmed}」。"));
        }
        if let Some(rest) = upper.strip_prefix("GB_")
            && !rest.is_empty()
        {
            if let Some(found) = resolve_explicit_market_symbol("US", rest) {
                return Ok(found);
            }
            return Err(format!("未找到美股代码「{trimmed}」。"));
        }
        if upper.len() == 8
            && let Some((mkt, sym)) = upper.split_at_checked(2)
            && matches!(mkt, "SH" | "SZ" | "BJ")
            && sym.bytes().all(|b| b.is_ascii_digit())
        {
            if let Some(found) = resolve_explicit_market_symbol(mkt, sym) {
                return Ok(found);
            }
            return Err(format!("未找到代码为「{trimmed}」的标的。"));
        }
        if upper.starts_with("US")
            && let Some(&pos) = idx.by_ts_code.get(&format!("{upper}.US"))
        {
            return Ok(idx.all[pos].clone());
        }
        if let Some(rest) = upper.strip_prefix("US")
            && !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'/')
            && let Some(found) = resolve_explicit_market_symbol("US", rest)
        {
            return Ok(found);
        }

        // 4. Bare numeric code preserving leading zeros:
        //    - 6 digits: SH/SZ/BJ stock, index, ETF, or CSI index (prefers stock over index for `000001`)
        //    - 5 digits: strictly HK stock (`00700`, `02202`), NEVER falls into 6-digit A-shares!
        if trimmed.bytes().all(|b| b.is_ascii_digit()) {
            if trimmed.len() == 6 {
                if let Some(matches) = idx.by_symbol.get(trimmed)
                    && !matches.is_empty()
                {
                    return Ok(best_candidate(idx, matches));
                }
                if let Some(mkt) = on_exchange_fund_market(trimmed)
                    && let Some(found) = resolve_explicit_market_symbol(mkt, trimmed)
                {
                    return Ok(found);
                }
                if is_bj_stock_code(trimmed)
                    && let Some(found) = resolve_explicit_market_symbol("BJ", trimmed)
                {
                    return Ok(found);
                }
                if is_bj_index_code(trimmed)
                    && let Some(found) = resolve_explicit_market_symbol("BJ", trimmed)
                {
                    return Ok(found);
                }
                return Err(format!("未找到代码为「{trimmed}」的标的。"));
            }
            if trimmed.len() == 5 {
                if let Some(found) = resolve_explicit_market_symbol("HK", trimmed) {
                    return Ok(found);
                }
                return Err(format!("未找到 5 位港股代码「{trimmed}」。"));
            }
        }

        // 5. Exact name (case-insensitive for mixed ASCII names like TCL科技)
        let lower = trimmed.to_lowercase();
        if let Some(matches) = idx.by_name_lower.get(&lower)
            && !matches.is_empty()
        {
            return Ok(best_candidate(idx, matches));
        }

        // 6. All-uppercase ASCII tickers prefer exact US symbol (e.g. `AAPL`, `NVDA`, `TSLA`, `BABA`)
        if trimmed.is_ascii() {
            let is_all_upper = trimmed.bytes().any(|b| b.is_ascii_uppercase())
                && !trimmed.bytes().any(|b| b.is_ascii_lowercase());
            if is_all_upper && let Some(found) = resolve_explicit_market_symbol("US", &upper) {
                return Ok(found);
            }

            // 7. Exact pinyin initials (cnspell) for A-shares / indices / ETFs
            if let Some(matches) = idx.by_cnspell.get(&lower)
                && !matches.is_empty()
            {
                return Ok(best_candidate(idx, matches));
            }

            // 8. Case-insensitive US ticker fallback (e.g. `aapl`, `nvda`, `tsla`)
            if let Some(found) = resolve_explicit_market_symbol("US", &upper) {
                return Ok(found);
            }
        }

        Err(format!(
            "未找到标的「{trimmed}」，请输入代码（如 002241.SZ / 920799.BJ / 00700.HK / AAPL.US / 000001.SH / 510300.SH / 100.NDX）、名称或拼音简称。"
        ))
    }

    pub fn search(query: &str, limit: usize) -> Vec<Self> {
        Self::search_filtered(query, None, None, limit)
    }

    pub fn search_filtered(
        query: &str,
        markets: Option<&[String]>,
        kinds: Option<&[String]>,
        limit: usize,
    ) -> Vec<Self> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let max_results = limit.clamp(1, 50);
        let q_lower = trimmed.to_lowercase();
        let q_upper = trimmed.to_ascii_uppercase();
        let is_ascii = trimmed.is_ascii();
        let idx = index();

        let market_filter: Option<HashSet<String>> = markets
            .filter(|list| !list.is_empty())
            .map(|list| list.iter().map(|s| s.trim().to_ascii_uppercase()).collect());
        let kind_filter: Option<HashSet<String>> = kinds
            .filter(|list| !list.is_empty())
            .map(|list| list.iter().map(|s| s.trim().to_ascii_lowercase()).collect());

        let passes_filter = |item: &Instrument| -> bool {
            if let Some(ref mf) = market_filter
                && !mf.contains(item.market.as_ref())
            {
                return false;
            }
            if let Some(ref kf) = kind_filter
                && !kf.contains(item.kind.as_ref())
            {
                return false;
            }
            true
        };

        // Pre-normalize common search aliases so typing `gb_aapl`, `r_hk00700`, `usAAPL`, `600519.SS` matches cleanly.
        let alias_upper = q_upper.strip_suffix(".SS").map(|s| format!("{s}.SH"));
        let us_prefix_alias = q_upper
            .strip_prefix("US")
            .filter(|_| !idx.by_ts_code.contains_key(&format!("{q_upper}.US")));
        let stripped_prefix = q_lower
            .strip_prefix("r_hk")
            .or_else(|| q_lower.strip_prefix("gb_"))
            .or_else(|| q_lower.strip_prefix("hk"))
            .or_else(|| q_lower.strip_prefix("us"))
            .or_else(|| q_lower.strip_prefix("sh"))
            .or_else(|| q_lower.strip_prefix("sz"))
            .or_else(|| q_lower.strip_prefix("bj"));

        let mut scored: Vec<(u8, u8, u8, usize)> = Vec::new();

        for (pos, item) in idx.all.iter().enumerate() {
            if !passes_filter(item) {
                continue;
            }

            let score = if is_ascii {
                let sym_upper = item.symbol.to_ascii_uppercase();
                let ts_upper = item.ts_code();
                let tx_lower = item.tencent_code();
                let sina_lower = item.sina_code();
                let spell_lower = item.cnspell.to_lowercase();
                let name_lower = item.name.to_lowercase();

                if sym_upper == q_upper
                    || ts_upper == q_upper
                    || alias_upper.as_deref() == Some(ts_upper.as_str())
                    || tx_lower.as_deref() == Some(q_lower.as_str())
                    || sina_lower.as_deref() == Some(q_lower.as_str())
                    || (item.market == "HK"
                        && q_lower.starts_with("hk")
                        && item.symbol.as_ref() == &q_lower[2..])
                    || (item.market == "US" && us_prefix_alias == Some(sym_upper.as_str()))
                {
                    Some(0)
                } else if name_lower == q_lower {
                    Some(1)
                } else if !spell_lower.is_empty() && spell_lower == q_lower {
                    Some(2)
                } else if sym_upper.starts_with(&q_upper)
                    || ts_upper.starts_with(&q_upper)
                    || tx_lower
                        .as_deref()
                        .is_some_and(|code| code.starts_with(&q_lower))
                    || sina_lower
                        .as_deref()
                        .is_some_and(|code| code.starts_with(&q_lower))
                    || (item.market == "HK"
                        && stripped_prefix
                            .is_some_and(|rest| !rest.is_empty() && item.symbol.starts_with(rest))
                        && (q_lower.starts_with("hk") || q_lower.starts_with("r_hk")))
                {
                    Some(3)
                } else if !spell_lower.is_empty() && spell_lower.starts_with(&q_lower) {
                    Some(5)
                } else if sym_upper.contains(&q_upper) {
                    Some(6)
                } else if name_lower.contains(&q_lower) {
                    Some(7)
                } else if !spell_lower.is_empty() && spell_lower.contains(&q_lower) {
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
                scored.push((
                    rank,
                    market_priority(&item.market),
                    kind_priority(&item.kind),
                    pos,
                ));
            }
        }

        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| idx.all[a.3].symbol.cmp(&idx.all[b.3].symbol))
                .then_with(|| idx.all[a.3].market.cmp(&idx.all[b.3].market))
        });
        scored.truncate(max_results);

        let mut results: Vec<Instrument> = scored
            .into_iter()
            .map(|(_, _, _, pos)| idx.all[pos].clone())
            .collect();

        // Synthesize dynamic match for valid unindexed ETF / BJ / CSI / Global codes so any
        // directly typed code (like `512999`, `830799.BJ`, `930999.CSI`, `100.DJI`) can be selected immediately.
        if results.is_empty()
            && let Ok(dynamic) = Self::lookup(trimmed)
            && passes_filter(&dynamic)
        {
            results.push(dynamic);
        }

        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_full_multi_market_index_preserving_leading_zeros() {
        assert!(Instrument::count_by_market("SH") > 2200);
        assert!(Instrument::count_by_market("SZ") > 2800);
        assert!(Instrument::count_by_market("BJ") >= 267);
        assert!(Instrument::count_by_market("HK") >= 4400);
        assert!(Instrument::count_by_market("US") >= 14000);
        assert!(Instrument::count_by_market("CSI") >= 8);
        assert!(Instrument::count_by_market("GLOBAL") >= 10);
        assert!(Instrument::total_count() > 24_000);

        // Goertek aliases
        for alias in [
            "002241.SZ",
            "sz002241",
            "SZ002241",
            "002241",
            "歌尔股份",
            "gegf",
            "SZ:stock:002241",
        ] {
            let item = Instrument::lookup(alias).unwrap();
            assert_eq!(item.symbol, "002241");
            assert_eq!(item.market, "SZ");
            assert_eq!(item.kind, "stock");
            assert_eq!(item.name, "歌尔股份");
            assert_eq!(item.currency, "CNY");
            assert_eq!(item.price_decimals, 2);
            assert_eq!(item.volume_unit, "手");
            assert!(item.has_orderbook());
            assert!(item.supports_a_share_kline());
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

        // Beijing Stock Exchange (indexed 920799 & legacy prefix 830799)
        let bj_arrj = Instrument::lookup("920799.BJ").unwrap();
        assert_eq!(bj_arrj.market, "BJ");
        assert_eq!(bj_arrj.kind, "stock");
        assert_eq!(bj_arrj.name, "艾融软件");
        assert_eq!(bj_arrj.tencent_code().as_deref(), Some("bj920799"));
        assert_eq!(bj_arrj.eastmoney_secid(), "0.920799");
        assert!(bj_arrj.has_orderbook());
        assert!(bj_arrj.supports_a_share_kline());

        let bj_legacy = Instrument::lookup("830799.BJ").unwrap();
        assert_eq!(bj_legacy.market, "BJ");
        assert_eq!(bj_legacy.symbol, "830799");
        assert_eq!(bj_legacy.tencent_code().as_deref(), Some("bj830799"));

        // HK stock aliases
        for alias in [
            "00700.HK",
            "700.HK",
            "hk00700",
            "r_hk00700",
            "00700",
            "腾讯控股",
        ] {
            let hk = Instrument::lookup(alias).unwrap();
            assert_eq!(hk.market, "HK");
            assert_eq!(hk.kind, "stock");
            assert_eq!(hk.symbol, "00700");
            assert_eq!(hk.name, "腾讯控股");
            assert_eq!(hk.tencent_code().as_deref(), Some("r_hk00700"));
            assert_eq!(hk.eastmoney_secid(), "128.00700");
            assert_eq!(hk.currency, "HKD");
            assert_eq!(hk.volume_unit, "股");
            assert_eq!(hk.timezone, "Asia/Hong_Kong");
            assert!(!hk.has_orderbook());
            assert!(!hk.supports_a_share_kline());
        }

        // US stock aliases (including dotted ticker BRK.B)
        for alias in ["AAPL.US", "usAAPL", "gb_aapl", "AAPL", "aapl", "苹果公司"] {
            let us = Instrument::lookup(alias).unwrap();
            assert_eq!(us.market, "US");
            assert_eq!(us.kind, "stock");
            assert_eq!(us.symbol, "AAPL");
            assert_eq!(us.sina_code().as_deref(), Some("gb_aapl"));
            assert_eq!(us.tencent_code(), None);
            assert_eq!(us.currency, "USD");
            assert_eq!(us.volume_unit, "股");
            assert_eq!(us.timezone, "America/New_York");
            assert!(!us.has_orderbook());
            assert!(!us.supports_a_share_kline());
        }
        let brkb = Instrument::lookup("BRK.B.US").unwrap();
        assert_eq!(brkb.market, "US");
        assert_eq!(brkb.symbol, "BRK.B");

        // On-exchange ETFs (indexed + dynamic prefix fallback)
        let etf = Instrument::lookup("510300.SH").unwrap();
        assert_eq!(etf.market, "SH");
        assert_eq!(etf.kind, "etf");
        assert_eq!(etf.price_decimals, 3);
        assert_eq!(etf.currency, "CNY");
        assert!(etf.has_orderbook());
        assert!(etf.supports_a_share_kline());

        let dyn_etf = Instrument::lookup("512999").unwrap();
        assert_eq!(dyn_etf.market, "SH");
        assert_eq!(dyn_etf.kind, "etf");
        assert_eq!(dyn_etf.price_decimals, 3);

        // CSI & Global indices
        let csi = Instrument::lookup("930599.CSI").unwrap();
        assert_eq!(csi.market, "CSI");
        assert_eq!(csi.kind, "index");
        assert_eq!(csi.eastmoney_secid(), "90.930599");
        assert!(!csi.supports_a_share_kline());

        let ndx = Instrument::lookup("100.NDX").unwrap();
        assert_eq!(ndx.market, "GLOBAL");
        assert_eq!(ndx.kind, "index");
        assert_eq!(ndx.ts_code(), "100.NDX");
        assert_eq!(ndx.eastmoney_secid(), "100.NDX");
        assert_eq!(ndx.timezone, "America/New_York");
        assert!(!ndx.supports_a_share_kline());

        let hsi = Instrument::lookup("100.HSI").unwrap();
        assert_eq!(hsi.timezone, "Asia/Hong_Kong");
        assert_eq!(hsi.global_rank_code(), Some("HSI"));

        // Wrong market and future-phase contracts still rejected cleanly
        assert!(
            Instrument::lookup("002241.SH")
                .unwrap_err()
                .contains("未找到")
        );
        assert!(
            Instrument::lookup("600519.SZ")
                .unwrap_err()
                .contains("未找到")
        );
        assert!(
            Instrument::lookup("bn:BTCUSDT")
                .unwrap_err()
                .contains("Phase 5")
        );
    }

    #[test]
    fn isolates_000001_sz_vs_sh_and_02202_hk_vs_002202_sz_collisions() {
        // 1. 000001.SZ (Ping An Bank) vs 000001.SH (SSE Composite Index)
        let sz_stock = Instrument::lookup("000001.SZ").unwrap();
        let sh_index = Instrument::lookup("000001.SH").unwrap();
        assert_eq!(sz_stock.storage_key(), "SZ:stock:000001");
        assert_eq!(sz_stock.name, "平安银行");
        assert_eq!(sz_stock.currency, "CNY");
        assert!(sz_stock.has_orderbook());

        assert_eq!(sh_index.storage_key(), "SH:index:000001");
        assert_eq!(sh_index.name, "上证指数");
        assert_eq!(sh_index.currency, "");
        assert!(!sh_index.has_orderbook());

        // Prefix forms map strictly
        assert_eq!(Instrument::lookup("sh000001").unwrap(), sh_index);
        assert_eq!(Instrument::lookup("sz000001").unwrap(), sz_stock);
        assert_eq!(Instrument::lookup("SH:index:000001").unwrap(), sh_index);
        assert_eq!(Instrument::lookup("SZ:stock:000001").unwrap(), sz_stock);

        // Search for bare `000001` surfaces BOTH Ping An Bank and SSE Composite Index
        let results_000001 = Instrument::search("000001", 10);
        let keys: Vec<String> = results_000001.iter().map(Instrument::storage_key).collect();
        assert!(keys.contains(&"SZ:stock:000001".to_string()));
        assert!(keys.contains(&"SH:index:000001".to_string()));

        // 2. 02202.HK (China Vanke) vs 002202.SZ (Goldwind)
        let hk_vanke = Instrument::lookup("02202.HK").unwrap();
        let sz_goldwind = Instrument::lookup("002202.SZ").unwrap();
        assert_eq!(hk_vanke.storage_key(), "HK:stock:02202");
        assert_eq!(hk_vanke.name, "万科企业");
        assert_eq!(hk_vanke.tencent_code().as_deref(), Some("r_hk02202"));
        assert!(!hk_vanke.supports_a_share_kline());

        assert_eq!(sz_goldwind.storage_key(), "SZ:stock:002202");
        assert_eq!(sz_goldwind.name, "金风科技");
        assert_eq!(sz_goldwind.tencent_code().as_deref(), Some("sz002202"));
        assert!(sz_goldwind.supports_a_share_kline());

        // 5-digit `02202` resolves strictly to HK Vanke; 6-digit `002202` resolves strictly to SZ Goldwind
        assert_eq!(Instrument::lookup("02202").unwrap(), hk_vanke);
        assert_eq!(Instrument::lookup("hk02202").unwrap(), hk_vanke);
        assert_eq!(Instrument::lookup("002202").unwrap(), sz_goldwind);
        assert_eq!(Instrument::lookup("sz002202").unwrap(), sz_goldwind);
    }

    #[test]
    fn searches_across_markets_with_ranking_and_filters() {
        let by_code = Instrument::search("000001", 10);
        assert_eq!(by_code[0].ts_code(), "000001.SZ");
        assert_eq!(by_code[0].name, "平安银行");

        let only_idx = Instrument::search_filtered("000001", None, Some(&["index".into()]), 10);
        assert_eq!(only_idx.len(), 1);
        assert_eq!(only_idx[0].storage_key(), "SH:index:000001");

        let by_pinyin = Instrument::search("gzmt", 10);
        assert_eq!(by_pinyin[0].ts_code(), "600519.SH");

        let by_name = Instrument::search("宁德时代", 10);
        assert_eq!(by_name[0].ts_code(), "300750.SZ");

        let gegf = Instrument::search("gegf", 10);
        assert!(gegf.len() >= 2);
        assert_eq!(gegf[0].ts_code(), "002241.SZ");
        assert_eq!(Instrument::lookup("gegf").unwrap().ts_code(), "002241.SZ");

        let bggf = Instrument::search("bggf", 10);
        assert!(bggf.len() >= 2);
        assert_eq!(Instrument::lookup("bggf").unwrap().ts_code(), "600010.SH");

        // Multi-market search
        let hk_res = Instrument::search("00700", 5);
        assert_eq!(hk_res[0].storage_key(), "HK:stock:00700");

        let us_res = Instrument::search("AAPL", 5);
        assert_eq!(us_res[0].storage_key(), "US:stock:AAPL");

        let bj_res = Instrument::search("艾融软件", 5);
        assert_eq!(bj_res[0].storage_key(), "BJ:stock:920799");

        let etf_res = Instrument::search("510300", 5);
        assert_eq!(etf_res[0].storage_key(), "SH:etf:510300");

        let only_us = Instrument::search_filtered("苹果", Some(&["US".into()]), None, 5);
        assert!(only_us.iter().all(|item| item.market == "US"));
        assert!(only_us.iter().any(|item| item.symbol == "AAPL"));

        assert!(Instrument::search("   ", 10).is_empty());
    }

    #[test]
    fn finds_anthropic_by_name_or_ticker() {
        for query in ["Anthropic", "ANT", "ANT.US", "gb_ant"] {
            let results = Instrument::search(query, 1);
            assert_eq!(
                results.first().map(Instrument::storage_key).as_deref(),
                Some("US:stock:ANT"),
                "search query: {query}"
            );
            assert_eq!(results[0].name, "Anthropic, PBC");
            assert_eq!(Instrument::lookup(query).unwrap(), results[0]);
        }
    }

    #[test]
    fn prefers_exact_us_tickers_over_ambiguous_legacy_prefixes() {
        for symbol in ["USB", "USM", "USPH"] {
            let canonical = format!("{symbol}.US");
            for query in [symbol.to_string(), symbol.to_ascii_lowercase()] {
                assert_eq!(Instrument::lookup(&query).unwrap().ts_code(), canonical);
                assert_eq!(Instrument::search(&query, 1)[0].ts_code(), canonical);
            }
        }
        for (query, expected) in [
            ("usAAPL", "AAPL.US"),
            ("gb_b", "B.US"),
            ("gb_usb", "USB.US"),
        ] {
            assert_eq!(Instrument::lookup(query).unwrap().ts_code(), expected);
            assert_eq!(Instrument::search(query, 1)[0].ts_code(), expected);
        }
    }
}
