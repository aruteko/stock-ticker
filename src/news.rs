//! Headlines from NHK's RSS feed of main news.

use std::time::Duration;

use crate::quotes::Entry;

const FEED: &str = "https://news.web.nhk/n-data/conf/na/rss/cat0.xml";
/// Only pages on NHK's own sites are ever opened.
const SITES: [&str; 3] = ["https://news.web.nhk/", "https://www3.nhk.or.jp/", "https://www.nhk.or.jp/"];

fn headlines(xml: &str) -> Result<Vec<Entry>, roxmltree::Error> {
    let document = roxmltree::Document::parse(xml)?;
    Ok(document
        .descendants()
        .filter(|node| node.has_tag_name("item"))
        .filter_map(|item| {
            let field = |name: &str| {
                item.children().find(|c| c.has_tag_name(name)).and_then(|c| c.text()).map(str::trim)
            };
            let title = field("title").filter(|t| !t.is_empty())?;
            let link = field("link").filter(|l| SITES.iter().any(|site| l.starts_with(site)));
            Some(Entry {
                name: title.split_whitespace().collect::<Vec<_>>().join(" "),
                value: None,
                url: link.map(str::to_string),
            })
        })
        .collect())
}

pub fn fetch() -> Result<Vec<Entry>, Box<dyn std::error::Error>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let xml = agent
        .get(FEED)
        .header("User-Agent", "stock-ticker/0.1")
        .call()?
        .body_mut()
        .read_to_string()?;
    let entries = headlines(&xml)?;
    if entries.is_empty() {
        return Err("no headlines in the feed".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_titles_and_only_keeps_nhk_links() {
        let xml = r#"<rss><channel><title>feed</title>
            <item><title>今年の漢字は「嵐」 &amp; more</title><link>https://news.web.nhk/newsweb/na/a</link></item>
            <item><title>elsewhere</title><link>https://example.com/b</link></item>
        </channel></rss>"#;
        let entries = headlines(xml).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "今年の漢字は「嵐」 & more");
        assert!(entries[0].url.is_some());
        assert_eq!(entries[1].url, None);
    }
}
