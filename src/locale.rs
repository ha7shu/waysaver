//! Lightweight weekday/month localisation using `LC_ALL` / `LC_TIME` / `LANG`.
//!
//! Avoids pulling in `chrono/unstable-locales` by expanding `%A`, `%a`, `%B`,
//! and `%b` before delegating the remaining `strftime` pattern to `chrono`.
//! Falls back cleanly to English for unsupported locales.

use std::{env, fmt::Write as _};

use chrono::{DateTime, Datelike, Local};

struct Names {
    weekdays: [&'static str; 7],       // Mon..Sun
    weekdays_short: [&'static str; 7], // Mon..Sun
    months: [&'static str; 12],        // Jan..Dec
    months_short: [&'static str; 12],  // Jan..Dec
}

fn names_for(lang: &str) -> Option<&'static Names> {
    match lang {
        "de" => Some(&DE),
        "fr" => Some(&FR),
        "es" => Some(&ES),
        "it" => Some(&IT),
        "pt" => Some(&PT),
        "nl" => Some(&NL),
        "pl" => Some(&PL),
        "sv" => Some(&SV),
        "da" => Some(&DA),
        "no" | "nb" => Some(&NO),
        "fi" => Some(&FI),
        "tr" => Some(&TR),
        "ru" => Some(&RU),
        "uk" => Some(&UK),
        _ => None,
    }
}

/// Detect the active 2-letter ISO language code from POSIX locale env vars.
pub fn system_lang() -> String {
    for var in ["LC_ALL", "LC_TIME", "LANG"] {
        if let Some(val) = env::var(var).ok().filter(|s| !s.is_empty()) {
            let code = extract_lang(&val);
            if !code.is_empty() {
                return code;
            }
        }
    }
    "en".to_string()
}

fn extract_lang(locale: &str) -> String {
    let base = locale.split(['.', '@', '_', '-']).next().unwrap_or("").trim().to_ascii_lowercase();
    if base == "c" || base == "posix" { "en".to_string() } else { base }
}

/// Format `now` with `strftime` pattern `fmt`, translating `%A`/`%a`/`%B`/`%b`
/// for supported `lang` codes, returned in upper case.
pub fn format_date(now: &DateTime<Local>, fmt: &str, lang: &str) -> String {
    let expanded = match names_for(lang) {
        Some(names) => expand_names(fmt, now, names),
        None => fmt.to_string(),
    };
    let mut s = String::new();
    // `validate_date_format` guards the CLI/config, but never panic while drawing.
    if write!(s, "{}", now.format(&expanded)).is_err() {
        s = fmt.to_string();
    }
    if lang == "tr" { uppercase_tr(&s) } else { s.to_uppercase() }
}

fn expand_names(fmt: &str, now: &DateTime<Local>, names: &Names) -> String {
    let wd = now.weekday().num_days_from_monday() as usize;
    let mo = now.month0() as usize;
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut chars = fmt.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('%') => out.push_str("%%"),
            Some('A') => escape_percents(names.weekdays[wd], &mut out),
            Some('a') => escape_percents(names.weekdays_short[wd], &mut out),
            Some('B') => escape_percents(names.months[mo], &mut out),
            Some('b') | Some('h') => escape_percents(names.months_short[mo], &mut out),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

fn escape_percents(s: &str, out: &mut String) {
    for ch in s.chars() {
        if ch == '%' {
            out.push_str("%%");
        } else {
            out.push(ch);
        }
    }
}

fn uppercase_tr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'i' => out.push('İ'),
            'ı' => out.push('I'),
            _ => out.extend(ch.to_uppercase()),
        }
    }
    out
}

const DE: Names = Names {
    weekdays: ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"],
    weekdays_short: ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"],
    months: [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ],
    months_short: [
        "Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez",
    ],
};

const FR: Names = Names {
    weekdays: ["Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche"],
    weekdays_short: ["Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim"],
    months: [
        "Janvier",
        "Février",
        "Mars",
        "Avril",
        "Mai",
        "Juin",
        "Juillet",
        "Août",
        "Septembre",
        "Octobre",
        "Novembre",
        "Décembre",
    ],
    months_short: [
        "Jan", "Fév", "Mar", "Avr", "Mai", "Juin", "Juil", "Août", "Sep", "Oct", "Nov", "Déc",
    ],
};

const ES: Names = Names {
    weekdays: ["Lunes", "Martes", "Miércoles", "Jueves", "Viernes", "Sábado", "Domingo"],
    weekdays_short: ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"],
    months: [
        "Enero",
        "Febrero",
        "Marzo",
        "Abril",
        "Mayo",
        "Junio",
        "Julio",
        "Agosto",
        "Septiembre",
        "Octubre",
        "Noviembre",
        "Diciembre",
    ],
    months_short: [
        "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
    ],
};

const IT: Names = Names {
    weekdays: ["Lunedì", "Martedì", "Mercoledì", "Giovedì", "Venerdì", "Sabato", "Domenica"],
    weekdays_short: ["Lun", "Mar", "Mer", "Gio", "Ven", "Sab", "Dom"],
    months: [
        "Gennaio",
        "Febbraio",
        "Marzo",
        "Aprile",
        "Maggio",
        "Giugno",
        "Luglio",
        "Agosto",
        "Settembre",
        "Ottobre",
        "Novembre",
        "Dicembre",
    ],
    months_short: [
        "Gen", "Feb", "Mar", "Apr", "Mag", "Giu", "Lug", "Ago", "Set", "Ott", "Nov", "Dic",
    ],
};

const PT: Names = Names {
    weekdays: [
        "Segunda-feira",
        "Terça-feira",
        "Quarta-feira",
        "Quinta-feira",
        "Sexta-feira",
        "Sábado",
        "Domingo",
    ],
    weekdays_short: ["Seg", "Ter", "Qua", "Qui", "Sex", "Sáb", "Dom"],
    months: [
        "Janeiro",
        "Fevereiro",
        "Março",
        "Abril",
        "Maio",
        "Junho",
        "Julho",
        "Agosto",
        "Setembro",
        "Outubro",
        "Novembro",
        "Dezembro",
    ],
    months_short: [
        "Jan", "Fev", "Mar", "Abr", "Mai", "Jun", "Jul", "Ago", "Set", "Out", "Nov", "Dez",
    ],
};

const NL: Names = Names {
    weekdays: ["Maandag", "Dinsdag", "Woensdag", "Donderdag", "Vrijdag", "Zaterdag", "Zondag"],
    weekdays_short: ["Ma", "Di", "Wo", "Do", "Vr", "Za", "Zo"],
    months: [
        "Januari",
        "Februari",
        "Maart",
        "April",
        "Mei",
        "Juni",
        "Juli",
        "Augustus",
        "September",
        "Oktober",
        "November",
        "December",
    ],
    months_short: [
        "Jan", "Feb", "Mrt", "Apr", "Mei", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dec",
    ],
};

const PL: Names = Names {
    weekdays: ["Poniedziałek", "Wtorek", "Środa", "Czwartek", "Piątek", "Sobota", "Niedziela"],
    weekdays_short: ["Pon", "Wt", "Śr", "Czw", "Pt", "Sob", "Nd"],
    months: [
        "Stycznia",
        "Lutego",
        "Marca",
        "Kwietnia",
        "Maja",
        "Czerwca",
        "Lipca",
        "Sierpnia",
        "Września",
        "Października",
        "Listopada",
        "Grudnia",
    ],
    months_short: [
        "Sty", "Lut", "Mar", "Kwi", "Maj", "Cze", "Lip", "Sie", "Wrz", "Paź", "Lis", "Gru",
    ],
};

const SV: Names = Names {
    weekdays: ["Måndag", "Tisdag", "Onsdag", "Torsdag", "Fredag", "Lördag", "Söndag"],
    weekdays_short: ["Mån", "Tis", "Ons", "Tor", "Fre", "Lör", "Sön"],
    months: [
        "Januari",
        "Februari",
        "Mars",
        "April",
        "Maj",
        "Juni",
        "Juli",
        "Augusti",
        "September",
        "Oktober",
        "November",
        "December",
    ],
    months_short: [
        "Jan", "Feb", "Mar", "Apr", "Maj", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dec",
    ],
};

const DA: Names = Names {
    weekdays: ["Mandag", "Tirsdag", "Onsdag", "Torsdag", "Fredag", "Lørdag", "Søndag"],
    weekdays_short: ["Man", "Tir", "Ons", "Tor", "Fre", "Lør", "Søn"],
    months: [
        "Januar",
        "Februar",
        "Marts",
        "April",
        "Maj",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "December",
    ],
    months_short: [
        "Jan", "Feb", "Mar", "Apr", "Maj", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dec",
    ],
};

const NO: Names = Names {
    weekdays: ["Mandag", "Tirsdag", "Onsdag", "Torsdag", "Fredag", "Lørdag", "Søndag"],
    weekdays_short: ["Man", "Tir", "Ons", "Tor", "Fre", "Lør", "Søn"],
    months: [
        "Januar",
        "Februar",
        "Mars",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Desember",
    ],
    months_short: [
        "Jan", "Feb", "Mar", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Des",
    ],
};

const FI: Names = Names {
    weekdays: [
        "Maanantai",
        "Tiistai",
        "Keskiviikko",
        "Torstai",
        "Perjantai",
        "Lauantai",
        "Sunnuntai",
    ],
    weekdays_short: ["Ma", "Ti", "Ke", "To", "Pe", "La", "Su"],
    months: [
        "Tammikuuta",
        "Helmikuuta",
        "Maaliskuuta",
        "Huhtikuuta",
        "Toukokuuta",
        "Kesäkuuta",
        "Heinäkuuta",
        "Elokuuta",
        "Syyskuuta",
        "Lokakuuta",
        "Marraskuuta",
        "Joulukuuta",
    ],
    months_short: [
        "Tammi", "Helmi", "Maalis", "Huhti", "Touko", "Kesä", "Heinä", "Elo", "Syys", "Loka",
        "Marras", "Joulu",
    ],
};

const TR: Names = Names {
    weekdays: ["Pazartesi", "Salı", "Çarşamba", "Perşembe", "Cuma", "Cumartesi", "Pazar"],
    weekdays_short: ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"],
    months: [
        "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
        "Kasım", "Aralık",
    ],
    months_short: [
        "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
    ],
};

const RU: Names = Names {
    weekdays: ["Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота", "Воскресенье"],
    weekdays_short: ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"],
    months: [
        "Января",
        "Февраля",
        "Марта",
        "Апреля",
        "Мая",
        "Июня",
        "Июля",
        "Августа",
        "Сентября",
        "Октября",
        "Ноября",
        "Декабря",
    ],
    months_short: [
        "Янв", "Фев", "Мар", "Апр", "Май", "Июн", "Июл", "Авг", "Сен", "Окт", "Ноя", "Дек",
    ],
};

const UK: Names = Names {
    weekdays: ["Понеділок", "Вівторок", "Середа", "Четвер", "П'ятниця", "Субота", "Неділя"],
    weekdays_short: ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Нд"],
    months: [
        "Січня",
        "Лютого",
        "Березня",
        "Квітня",
        "Травня",
        "Червня",
        "Липня",
        "Серпня",
        "Вересня",
        "Жовтня",
        "Листопада",
        "Грудня",
    ],
    months_short: [
        "Січ", "Лют", "Бер", "Кві", "Тра", "Чер", "Лип", "Сер", "Вер", "Жов", "Лис", "Гру",
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock;
    use crate::text;

    #[test]
    fn extracts_language_codes() {
        assert_eq!(extract_lang("de_DE.UTF-8"), "de");
        assert_eq!(extract_lang("pt-BR.UTF-8"), "pt");
        assert_eq!(extract_lang("fr_FR@euro"), "fr");
        assert_eq!(extract_lang("C.UTF-8"), "en");
        assert_eq!(extract_lang("POSIX"), "en");
    }

    #[test]
    fn formats_supported_locales_and_respects_percent_escape() {
        let dt = clock::parse_local_datetime("2026-12-24 10:09:42").unwrap();
        assert_eq!(format_date(&dt, "%A · %-d %B %Y", "de"), "DONNERSTAG · 24 DEZEMBER 2026");
        assert_eq!(format_date(&dt, "%A · %-d %B %Y", "fr"), "JEUDI · 24 DÉCEMBRE 2026");
        assert_eq!(format_date(&dt, "%A %% %B", "es"), "JUEVES % DICIEMBRE");
        assert_eq!(format_date(&dt, "%A · %-d %B %Y", "ru"), "ЧЕТВЕРГ · 24 ДЕКАБРЯ 2026");
        assert_eq!(format_date(&dt, "%B", "tr"), "ARALIK");
        assert_eq!(format_date(&dt, "%A", "en"), "THURSDAY");
    }

    #[test]
    fn embedded_font_covers_every_locale_glyph() {
        let face = text::font();
        for names in [&DE, &FR, &ES, &IT, &PT, &NL, &PL, &SV, &DA, &NO, &FI, &TR, &RU, &UK] {
            for word in names
                .weekdays
                .iter()
                .chain(&names.weekdays_short)
                .chain(&names.months)
                .chain(&names.months_short)
            {
                for ch in word.to_uppercase().chars() {
                    assert!(
                        face.glyph_index(ch).is_some(),
                        "missing glyph '{ch}' (U+{:04X}) in word '{word}'",
                        ch as u32
                    );
                }
            }
        }
    }
}
