use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
pub(crate) struct Instrument {
    pub market: &'static str,
    pub kind: &'static str,
    pub symbol: &'static str,
    pub name: &'static str,
}

pub(crate) const SAMPLE: Instrument = Instrument {
    market: "SZ",
    kind: "stock",
    symbol: "002241",
    name: "歌尔股份",
};

impl Instrument {
    pub fn ts_code(self) -> String {
        format!("{}.{}", self.symbol, self.market)
    }

    pub fn tencent_code(self) -> String {
        format!("{}{}", self.market.to_ascii_lowercase(), self.symbol)
    }

    pub fn lookup(input: &str) -> Result<Self, String> {
        let input = input.trim();
        let ts_code = SAMPLE.ts_code();
        if input == SAMPLE.name
            || [SAMPLE.symbol, &ts_code, &SAMPLE.tencent_code(), "gegf"]
                .iter()
                .any(|alias| input.eq_ignore_ascii_case(alias))
        {
            Ok(SAMPLE)
        } else {
            Err(format!("当前支持查询{}（{ts_code}）。", SAMPLE.name))
        }
    }
}
