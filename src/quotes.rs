//! Quotes from TradingView's unofficial scanner endpoint.

use std::time::Duration;

use serde_json::{json, Value};

use crate::news;
use crate::settings::{Mode, Settings};

/// How many gainers, and how many losers, the movers mode shows.
const MOVERS: usize = 30;

/// One thing that scrolls by: a quote, or just a message.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// Price and change from the previous close.
    pub value: Option<(f64, f64)>,
    pub url: Option<String>,
}

impl Entry {
    pub fn notice(text: impl Into<String>) -> Entry {
        Entry { name: text.into(), value: None, url: None }
    }
}

type Failure = Box<dyn std::error::Error>;

struct Row {
    symbol: String,
    name: String,
    price: f64,
    change: f64,
}

fn scan(market: &str, mut body: Value) -> Result<Vec<Row>, Failure> {
    body["columns"] = json!(["description", "close", "change_abs"]);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let text = agent
        .post(&format!("https://scanner.tradingview.com/{market}/scan"))
        .header("Content-Type", "application/json")
        .header("User-Agent", "stock-ticker/0.1")
        .send(body.to_string())?
        .body_mut()
        .read_to_string()?;
    let parsed: Value = serde_json::from_str(&text)?;
    let rows = parsed["data"].as_array().ok_or("no data field")?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let d = &row["d"];
            Some(Row {
                symbol: row["s"].as_str()?.to_string(),
                name: d[0].as_str()?.to_string(),
                price: d[1].as_f64()?,
                change: d[2].as_f64()?,
            })
        })
        .collect())
}

/// Scanner symbols that could be meant by one typed word, best first.
fn candidates(word: &str) -> Vec<String> {
    const CURRENCIES: [&str; 10] = ["USD", "JPY", "EUR", "GBP", "AUD", "NZD", "CAD", "CHF", "CNY", "HKD"];
    let single = |s: &str| vec![s.to_string()];
    match word {
        "日経平均" | "日経225" | "NI225" | "N225" => single("TVC:NI225"),
        "TOPIX" => single("TSE:TOPIX"),
        "NYダウ" | "ダウ" | "DJI" => single("TVC:DJI"),
        "S&P500" | "SP500" | "SPX" => single("SP:SPX"),
        "ナスダック" | "NASDAQ" | "IXIC" => single("NASDAQ:IXIC"),
        "ドル円" => single("FX_IDC:USDJPY"),
        "ユーロ円" => single("FX_IDC:EURJPY"),
        _ if word.contains(':') => single(word),
        _ if word.len() == 6
            && word.is_ascii()
            && CURRENCIES.contains(&&word[..3])
            && CURRENCIES.contains(&&word[3..]) =>
        {
            vec![format!("FX_IDC:{word}")]
        }
        _ => ["NASDAQ", "NYSE", "AMEX"].iter().map(|x| format!("{x}:{word}")).collect(),
    }
}

/// The Yahoo! Finance Japan page for a scanner symbol.
fn page(symbol: &str) -> Option<String> {
    let (exchange, ticker) = symbol.split_once(':')?;
    let code = match symbol {
        "TVC:NI225" => "998407.O".to_string(),
        "TSE:TOPIX" => "998405.T".to_string(),
        "TVC:DJI" => "%5EDJI".to_string(),
        "SP:SPX" => "%5EGSPC".to_string(),
        "NASDAQ:IXIC" => "%5EIXIC".to_string(),
        _ => {
            // Only plain tickers go into a URL that will be opened.
            if ticker.is_empty() || !ticker.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
                return None;
            }
            match exchange {
                "TSE" => format!("{ticker}.T"),
                "FX_IDC" => format!("{ticker}=FX"),
                _ => ticker.to_string(),
            }
        }
    };
    Some(format!("https://finance.yahoo.co.jp/quote/{code}"))
}

fn entry(row: &Row) -> Entry {
    Entry {
        name: row.name.clone(),
        value: Some((row.price, row.change)),
        url: page(&row.symbol),
    }
}

/// Entries for the registered words, in the order they were registered.
fn registered(market: &str, words: &[(String, Vec<String>)]) -> Result<Vec<Entry>, Failure> {
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let tickers: Vec<&String> = words.iter().flat_map(|(_, c)| c).collect();
    let rows = scan(market, json!({"options": {"lang": "ja"}, "symbols": {"tickers": tickers}}))?;
    Ok(words
        .iter()
        .map(|(word, candidates)| {
            candidates
                .iter()
                .find_map(|symbol| rows.iter().find(|r| &r.symbol == symbol))
                .map(entry)
                .unwrap_or_else(|| Entry::notice(format!("{word} は見つかりません")))
        })
        .collect())
}

fn movers(order: &str) -> Result<Vec<Entry>, Failure> {
    let rows = scan(
        "japan",
        json!({
            "options": {"lang": "ja"},
            "range": [0, MOVERS],
            "sort": {"sortBy": "change", "sortOrder": order},
            "filter": [
                {"left": "exchange", "operation": "equal", "right": "TSE"},
                {"left": "type", "operation": "equal", "right": "stock"}
            ]
        }),
    )?;
    Ok(rows.iter().map(entry).collect())
}

pub fn fetch(settings: &Settings) -> Result<Vec<Entry>, Failure> {
    let japan: Vec<_> = settings
        .japan
        .iter()
        .map(|code| (code.clone(), vec![format!("TSE:{code}")]))
        .collect();
    let mut entries = match settings.mode {
        Mode::Japan => registered("japan", &japan)?,
        Mode::Mixed => {
            let others: Vec<_> = settings.others.iter().map(|w| (w.clone(), candidates(w))).collect();
            let mut entries = registered("japan", &japan)?;
            entries.extend(registered("global", &others)?);
            entries
        }
        Mode::Movers => {
            let mut entries = movers("desc")?;
            entries.extend(movers("asc")?);
            entries
        }
        Mode::News => news::fetch()?,
    };
    if entries.is_empty() {
        entries.push(Entry::notice("銘柄が登録されていません"));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_scanner_symbols() {
        assert_eq!(candidates("日経平均"), ["TVC:NI225"]);
        assert_eq!(candidates("GBPJPY"), ["FX_IDC:GBPJPY"]);
        assert_eq!(candidates("IBM"), ["NASDAQ:IBM", "NYSE:IBM", "AMEX:IBM"]);
    }

    #[test]
    fn symbols_become_yahoo_pages() {
        let url = |s| page(s).unwrap();
        assert!(url("TSE:7203").ends_with("/quote/7203.T"));
        assert!(url("FX_IDC:USDJPY").ends_with("/quote/USDJPY=FX"));
        assert!(url("NYSE:BRK.B").ends_with("/quote/BRK.B"));
        assert_eq!(page("NYSE:A/../B"), None);
    }
}
