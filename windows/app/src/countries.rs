//! Countries for the sign-in picker (ISO 3166-1 alpha-2, the code eufy's login takes), search, and Windows' idea of
//! where the user is (their region setting).

const LIST: &str = "AD Andorra|AE United Arab Emirates|AF Afghanistan|AG Antigua and Barbuda|AI Anguilla|AL Albania|AM Armenia|AO Angola|AR Argentina|AS American Samoa|AT Austria|AU Australia|AW Aruba|AX Åland Islands|AZ Azerbaijan|BA Bosnia and Herzegovina|BB Barbados|BD Bangladesh|BE Belgium|BF Burkina Faso|BG Bulgaria|BH Bahrain|BI Burundi|BJ Benin|BL Saint Barthélemy|BM Bermuda|BN Brunei|BO Bolivia|BQ Caribbean Netherlands|BR Brazil|BS Bahamas|BT Bhutan|BW Botswana|BY Belarus|BZ Belize|CA Canada|CD Congo (DRC)|CF Central African Republic|CG Congo|CH Switzerland|CI Côte d'Ivoire|CK Cook Islands|CL Chile|CM Cameroon|CN China|CO Colombia|CR Costa Rica|CU Cuba|CV Cape Verde|CW Curaçao|CY Cyprus|CZ Czechia|DE Germany|DJ Djibouti|DK Denmark|DM Dominica|DO Dominican Republic|DZ Algeria|EC Ecuador|EE Estonia|EG Egypt|ER Eritrea|ES Spain|ET Ethiopia|FI Finland|FJ Fiji|FK Falkland Islands|FM Micronesia|FO Faroe Islands|FR France|GA Gabon|GB United Kingdom|GD Grenada|GE Georgia|GF French Guiana|GG Guernsey|GH Ghana|GI Gibraltar|GL Greenland|GM Gambia|GN Guinea|GP Guadeloupe|GQ Equatorial Guinea|GR Greece|GT Guatemala|GU Guam|GW Guinea-Bissau|GY Guyana|HK Hong Kong|HN Honduras|HR Croatia|HT Haiti|HU Hungary|ID Indonesia|IE Ireland|IL Israel|IM Isle of Man|IN India|IQ Iraq|IR Iran|IS Iceland|IT Italy|JE Jersey|JM Jamaica|JO Jordan|JP Japan|KE Kenya|KG Kyrgyzstan|KH Cambodia|KI Kiribati|KM Comoros|KN Saint Kitts and Nevis|KP North Korea|KR South Korea|KW Kuwait|KY Cayman Islands|KZ Kazakhstan|LA Laos|LB Lebanon|LC Saint Lucia|LI Liechtenstein|LK Sri Lanka|LR Liberia|LS Lesotho|LT Lithuania|LU Luxembourg|LV Latvia|LY Libya|MA Morocco|MC Monaco|MD Moldova|ME Montenegro|MF Saint Martin|MG Madagascar|MH Marshall Islands|MK North Macedonia|ML Mali|MM Myanmar|MN Mongolia|MO Macao|MP Northern Mariana Islands|MQ Martinique|MR Mauritania|MS Montserrat|MT Malta|MU Mauritius|MV Maldives|MW Malawi|MX Mexico|MY Malaysia|MZ Mozambique|NA Namibia|NC New Caledonia|NE Niger|NG Nigeria|NI Nicaragua|NL Netherlands|NO Norway|NP Nepal|NR Nauru|NU Niue|NZ New Zealand|OM Oman|PA Panama|PE Peru|PF French Polynesia|PG Papua New Guinea|PH Philippines|PK Pakistan|PL Poland|PM Saint Pierre and Miquelon|PR Puerto Rico|PS Palestine|PT Portugal|PW Palau|PY Paraguay|QA Qatar|RE Réunion|RO Romania|RS Serbia|RU Russia|RW Rwanda|SA Saudi Arabia|SB Solomon Islands|SC Seychelles|SD Sudan|SE Sweden|SG Singapore|SI Slovenia|SK Slovakia|SL Sierra Leone|SM San Marino|SN Senegal|SO Somalia|SR Suriname|SS South Sudan|ST São Tomé and Príncipe|SV El Salvador|SX Sint Maarten|SY Syria|SZ Eswatini|TC Turks and Caicos Islands|TD Chad|TG Togo|TH Thailand|TJ Tajikistan|TL Timor-Leste|TM Turkmenistan|TN Tunisia|TO Tonga|TR Türkiye|TT Trinidad and Tobago|TV Tuvalu|TW Taiwan|TZ Tanzania|UA Ukraine|UG Uganda|US United States|UY Uruguay|UZ Uzbekistan|VA Vatican City|VC Saint Vincent and the Grenadines|VE Venezuela|VG British Virgin Islands|VI U.S. Virgin Islands|VN Vietnam|VU Vanuatu|WF Wallis and Futuna|WS Samoa|XK Kosovo|YE Yemen|YT Mayotte|ZA South Africa|ZM Zambia|ZW Zimbabwe";

/// Other names people type (lower case).
const ALIASES: &[(&str, &[&str])] = &[
    ("GB", &["uk", "great britain", "britain", "england", "scotland", "wales", "northern ireland"]),
    ("US", &["usa", "america", "united states of america"]),
    ("AE", &["uae", "emirates", "dubai"]),
    ("KR", &["korea"]),
    ("NL", &["holland"]),
    ("CZ", &["czech republic"]),
    ("TR", &["turkey"]),
    ("CH", &["swiss"]),
];

pub fn all() -> Vec<(&'static str, &'static str)> { LIST.split('|').filter_map(|e| e.split_once(' ')).collect() }

pub fn name(code: &str) -> Option<&'static str> { all().into_iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, n)| n) }

pub fn is_valid(code: &str) -> bool { name(code).is_some() }

fn fold(s: &str) -> String {
    s.to_lowercase().chars().map(|c| match c { 'å' | 'á' | 'à' | 'â' | 'ã' => 'a', 'é' | 'è' | 'ê' => 'e', 'í' => 'i', 'ó' | 'ô' => 'o', 'ü' | 'ú' => 'u', 'ç' => 'c', o => o }).collect()
}

/// Countries matching `q` (name, code or alias), best first.
pub fn search(q: &str) -> Vec<(&'static str, &'static str)> {
    let q = fold(q.trim());
    let list = all();
    if q.is_empty() {
        return list;
    }
    let mut scored: Vec<(u8, (&str, &str))> = list
        .into_iter()
        .filter_map(|(c, n)| {
            let nf = fold(n);
            let aliases = ALIASES.iter().find(|a| a.0 == c).map(|a| a.1).unwrap_or(&[]);
            let score = if c.eq_ignore_ascii_case(&q) { 0 } else if nf.starts_with(&q) { 1 } else if aliases.iter().any(|a| a.starts_with(&q)) { 2 } else if nf.split(' ').any(|w| w.starts_with(&q)) { 3 } else if nf.contains(&q) { 4 } else { return None };
            Some((score, (c, n)))
        })
        .collect();
    scored.sort_by_key(|s| s.0);
    scored.into_iter().map(|s| s.1).collect()
}

/// The region set in macOS (System Settings → General → Language & Region), when it's a country.
#[cfg(target_os = "macos")]
pub fn detected() -> Option<String> { crate::mac::image::region().filter(|s| is_valid(s)).map(|s| s.to_uppercase()) }

/// The region set in Windows (Settings → Time & language → Region), when it's a country.
#[cfg(windows)]
pub fn detected() -> Option<String> {
    let mut buf = [0u16; 16];
    let n = unsafe { windows::Win32::Globalization::GetUserDefaultGeoName(&mut buf) };
    if n <= 1 {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..(n as usize - 1)]);
    is_valid(&s).then(|| s.to_uppercase())
}
