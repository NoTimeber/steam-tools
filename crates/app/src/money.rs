//! Steam 钱包币种:编号、代码、符号。

/// (钱包币种编号, ISO 代码, 符号;没有通用符号的为空)
const CURRENCIES: [(i64, &str, &str); 45] = [
    (1, "USD", "$"),
    (2, "GBP", "£"),
    (3, "EUR", "€"),
    (4, "CHF", ""),
    (5, "RUB", "₽"),
    (6, "PLN", ""),
    (7, "BRL", "R$"),
    (8, "JPY", "JP¥"),
    (9, "NOK", "kr "),
    (10, "IDR", "Rp "),
    (11, "MYR", "RM "),
    (12, "PHP", "₱"),
    (13, "SGD", "S$"),
    (14, "THB", "฿"),
    (15, "VND", "₫"),
    (16, "KRW", "₩"),
    (17, "TRY", "₺"),
    (18, "UAH", "₴"),
    (19, "MXN", "Mex$"),
    (20, "CAD", "C$"),
    (21, "AUD", "A$"),
    (22, "NZD", "NZ$"),
    (23, "CNY", "¥"),
    (24, "INR", "₹"),
    (25, "CLP", ""),
    (26, "PEN", ""),
    (27, "COP", "COL$"),
    (28, "ZAR", "R "),
    (29, "HKD", "HK$"),
    (30, "TWD", "NT$"),
    (31, "SAR", "SR "),
    (32, "AED", "AED "),
    (34, "ARS", ""),
    (35, "ILS", ""),
    (36, "BYN", ""),
    (37, "KZT", "₸"),
    (38, "KWD", ""),
    (39, "QAR", "QR "),
    (40, "CRC", "₡"),
    (41, "UYU", "$U "),
    (42, "BGN", ""),
    (43, "HRK", ""),
    (44, "CZK", ""),
    (45, "DKK", ""),
    (46, "HUF", ""),
];

fn find(id: i64) -> Option<&'static (i64, &'static str, &'static str)> {
    CURRENCIES.iter().find(|currency| currency.0 == id)
}

pub fn iso(id: i64) -> &'static str {
    find(id).map_or("", |currency| currency.1)
}

/// ISO 代码 → 钱包币种编号。
pub fn id(iso: &str) -> Option<i64> {
    CURRENCIES.iter().find(|currency| currency.1 == iso).map(|currency| currency.0)
}

/// 最小单位的金额,币种用 ISO 代码;不认识的币种也写上代码。
pub fn cents(cents: i64, iso: &str) -> String {
    let amount = cents as f64 / 100.0;
    if id(iso).is_none() { format!("{amount:.2} {iso}") } else { format(amount, id(iso)) }
}

/// 从钱包币种推断国家/地区。美元很多国家都用,推不出来。
pub fn country(id: i64) -> &'static str {
    match iso(id) {
        "" | "USD" => "",
        // ISO 4217 的前两位就是国家代码,欧元正好是 EU
        code => &code[..2],
    }
}

/// 「$12.30」;没有符号的写成「12.30 CNY」。
pub fn format(amount: f64, currency: Option<i64>) -> String {
    match currency.and_then(find) {
        Some((_, iso, "")) => format!("{amount:.2} {iso}"),
        Some((_, _, symbol)) => format!("{symbol}{amount:.2}"),
        None => format!("{amount:.2}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_with_symbol_or_code() {
        assert_eq!(format(12.3, Some(1)), "$12.30");
        assert_eq!(format(5.0, Some(23)), "¥5.00");
        assert_eq!(format(5.0, Some(4)), "5.00 CHF");
        assert_eq!(format(5.0, None), "5.00");
        assert_eq!(iso(34), "ARS");
        assert_eq!((cents(1230, "CNY"), cents(5, "XYZ")), ("¥12.30".to_owned(), "0.05 XYZ".to_owned()));
        assert_eq!((country(23), country(3), country(1), country(999)), ("CN", "EU", "", ""));
    }
}
