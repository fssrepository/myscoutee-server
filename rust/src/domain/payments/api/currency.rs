// java.util.Currency codes and default fraction digits from the Java 25.0.2 baseline.
pub fn currency_digits(code: &str) -> Option<i32> {
    match code {
        "XAG" | "XAU" | "XBA" | "XBB" | "XBC" | "XBD" | "XDR" | "XFO" | "XFU" | "XPD" | "XPT"
        | "XSU" | "XTS" | "XUA" | "XXX" => Some(-1),
        "ADP" | "BEF" | "BIF" | "BYB" | "BYR" | "CLP" | "DJF" | "ESP" | "GNF" | "GRD" | "ISK"
        | "ITL" | "JPY" | "KMF" | "KRW" | "LUF" | "MGF" | "PTE" | "PYG" | "ROL" | "RWF" | "TPE"
        | "TRL" | "UGX" | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => Some(0),
        "AED" | "AFA" | "AFN" | "ALL" | "AMD" | "ANG" | "AOA" | "ARS" | "ATS" | "AUD" | "AWG"
        | "AYM" | "AZM" | "AZN" | "BAM" | "BBD" | "BDT" | "BGL" | "BGN" | "BMD" | "BND" | "BOB"
        | "BOV" | "BRL" | "BSD" | "BTN" | "BWP" | "BYN" | "BZD" | "CAD" | "CDF" | "CHE" | "CHF"
        | "CHW" | "CNY" | "COP" | "COU" | "CRC" | "CSD" | "CUC" | "CUP" | "CVE" | "CYP" | "CZK"
        | "DEM" | "DKK" | "DOP" | "DZD" | "EEK" | "EGP" | "ERN" | "ETB" | "EUR" | "FIM" | "FJD"
        | "FKP" | "FRF" | "GBP" | "GEL" | "GHC" | "GHS" | "GIP" | "GMD" | "GTQ" | "GWP" | "GYD"
        | "HKD" | "HNL" | "HRK" | "HTG" | "HUF" | "IDR" | "IEP" | "ILS" | "INR" | "IRR" | "JMD"
        | "KES" | "KGS" | "KHR" | "KPW" | "KYD" | "KZT" | "LAK" | "LBP" | "LKR" | "LRD" | "LSL"
        | "LTL" | "LVL" | "MAD" | "MDL" | "MGA" | "MKD" | "MMK" | "MNT" | "MOP" | "MRO" | "MRU"
        | "MTL" | "MUR" | "MVR" | "MWK" | "MXN" | "MXV" | "MYR" | "MZM" | "MZN" | "NAD" | "NGN"
        | "NIO" | "NLG" | "NOK" | "NPR" | "NZD" | "PAB" | "PEN" | "PGK" | "PHP" | "PKR" | "PLN"
        | "QAR" | "RON" | "RSD" | "RUB" | "RUR" | "SAR" | "SBD" | "SCR" | "SDD" | "SDG" | "SEK"
        | "SGD" | "SHP" | "SIT" | "SKK" | "SLE" | "SLL" | "SOS" | "SRD" | "SRG" | "SSP" | "STD"
        | "STN" | "SVC" | "SYP" | "SZL" | "THB" | "TJS" | "TMM" | "TMT" | "TOP" | "TRY" | "TTD"
        | "TWD" | "TZS" | "UAH" | "USD" | "USN" | "USS" | "UYU" | "UZS" | "VEB" | "VED" | "VEF"
        | "VES" | "WST" | "XAD" | "XCD" | "XCG" | "YER" | "YUM" | "ZAR" | "ZMK" | "ZMW" | "ZWD"
        | "ZWG" | "ZWL" | "ZWN" | "ZWR" => Some(2),
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => Some(3),
        "CLF" => Some(4),
        _ => None,
    }
}
