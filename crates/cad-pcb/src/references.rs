use std::collections::{HashMap, HashSet};

/// Make imported references unique in file order and report any changes.
/// The supplied prefix is used for a bare question mark.
pub fn repair<'a>(
    references: impl IntoIterator<Item = (&'a mut String, &'a str)>,
) -> Option<String> {
    let references: Vec<_> = references.into_iter().collect();
    // Reserve existing names even when they appear later in the file.
    let mut used: HashSet<_> = references
        .iter()
        .map(|(reference, _)| reference.to_string())
        .collect();
    let mut suffixes = HashMap::new();
    let mut numbers = HashMap::new();
    let mut changes = Vec::new();
    for (reference, fallback) in references {
        if reference.is_empty() {
            continue;
        }
        let (stem, next) = if reference.ends_with('?') {
            let prefix = reference.trim_end_matches('?');
            let prefix = if prefix.is_empty() { fallback } else { prefix };
            (prefix.to_owned(), numbers.entry(prefix.to_owned()).or_insert(1))
        } else {
            let next = suffixes.entry(reference.clone()).or_insert(1);
            if *next == 1 {
                *next = 2;
                continue;
            }
            (format!("{reference}_"), next)
        };
        loop {
            let name = format!("{stem}{next}");
            *next += 1;
            if used.insert(name.clone()) {
                changes.push(format!("{} → {}", reference.escape_debug(), name.escape_debug()));
                *reference = name;
                break;
            }
        }
    }
    (!changes.is_empty()).then(|| format!("Renamed references: {}.", changes.join(", ")))
}
