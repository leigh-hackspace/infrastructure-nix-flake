//! The two files pi owns beside `models.json`, and the one rule that lets anything be
//! removed from either: **a run may only change what it can prove it added.**
//!
//! `settings.json` holds a person's theme, defaults and hand-added packages, and
//! `web-search.json` is written by the search extension itself when someone runs `/websearch`
//! — so neither file is this tool's, and a merge that removed a thing it merely *declared*
//! would be a config file replaced by a guess. `models.json`'s version of the same rule
//! (`prune_undeclared_providers`) lives with the model merge in `render.rs`; this module is
//! the half that merges the other two files, and the reason the rule is written once here
//! rather than twice is the shared provenance: both halves read the *status* file's lists,
//! which is the only place these files can be marked as ours.
use common_json::{emit, object, string_array, Json};

/// What one pass did to a file it only **partly** owns.
///
/// `models.json` is flake-owned in one place (a provider per declared endpoint) and
/// person-owned everywhere else, and the two files merged below are the same shape:
/// `settings.json` holds a person's theme, defaults and hand-added packages, and
/// `web-search.json` is written *by the extension itself* when someone runs
/// `/websearch`. So the merge rule has to be as narrow as the providers rule, and it
/// is: **this run may only change what it can prove it added.**
#[derive(Debug, Default)]
pub struct ManagedFile {
    /// Entries this run added.
    pub added: Vec<String>,
    /// Entries this run removed because it had added them and they are no longer
    /// declared. Nothing else is ever removed.
    pub removed: Vec<String>,
    /// Everything worth reading later, including every reason for touching nothing.
    pub warnings: Vec<String>,
    /// The text to write, or `None` for *leave this file exactly as it is* — which is
    /// also what keeps a 15-minute timer from rewriting two files in a home directory
    /// (and refreshing their mtimes) for no reason.
    pub text: Option<String>,
    /// What this run considers its own afterwards. This is the provenance the *next*
    /// run reads, and it lives in the status file rather than in the managed file:
    /// neither of those files is ours to mark up.
    pub managed: Vec<String>,
}

/// Parse a file we do not fully own. `None` means *do not touch it*, and the reason is
/// already in `out.warnings`: the only thing worse than a package that did not install
/// is a person's config file replaced by a guess.
pub fn parse_partly_owned(existing: &str, label: &str, out: &mut ManagedFile) -> Option<Json> {
    if existing.trim().is_empty() {
        return Some(object(Vec::new()));
    }
    match common_json::parse(existing) {
        Ok(d) => Some(d),
        Err(e) => {
            out.warnings.push(format!("{label} is not readable JSON ({e}); leaving it untouched"));
            None
        }
    }
}

/// Write it, unless writing it would change nothing.
pub fn finish(existing: &str, doc: &Json, out: &mut ManagedFile) {
    let text = emit(doc, 2) + "\n";
    out.text = if text.trim() == existing.trim() { None } else { Some(text) };
}

/// The top-level keys of `doc` except those in `skip`.
///
/// Order is alphabetical, because `common_json::parse` keys objects through a
/// `BTreeMap`. That means the *first* write of a hand-written `settings.json`
/// reorders its keys — the values and their meanings are untouched, and JSON objects
/// are unordered, but it is a visible change to a file someone else maintains, so it
/// is written down here and in `docs/pi-web-search.md` rather than discovered there.
pub fn kept_keys(doc: &Json, skip: &[&str]) -> Vec<(String, Json)> {
    match doc {
        Json::Obj(map) => map
            .iter()
            .filter(|(k, _)| !skip.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// `settings.json`'s `packages` list: union in what the flake declares, drop only what
/// a previous run of this tool added and the flake no longer declares.
///
/// Why a merge and not a write: `packages` is the one line of `settings.json` the
/// flake has any business with. The file also holds `defaultProvider`, `defaultModel`
/// and `defaultThinkingLevel`, which are a person's, and pi's package declarations are
/// a plain list — replacing the list would silently uninstall somebody's extension on
/// the next start.
pub fn merge_packages(existing: &str, declared: &[String], previously_managed: &[String], label: &str) -> ManagedFile {
    let mut out = ManagedFile::default();
    let Some(doc) = parse_partly_owned(existing, label, &mut out) else {
        return out;
    };
    if existing.trim().is_empty() && declared.is_empty() {
        // Nothing to declare and nothing to preserve: do not invent a settings file.
        return out;
    }

    let mut list: Vec<String> = Vec::new();
    match doc.get("packages") {
        None | Some(Json::Null) => {}
        Some(Json::Arr(items)) => {
            for item in items {
                match item.as_str() {
                    Some(s) => list.push(s.to_string()),
                    None => {
                        // A package entry that is not a string is something this reader
                        // does not understand, and re-emitting the array would drop it.
                        out.warnings.push(format!("{label} has a `packages` entry that is not a string; leaving it untouched"));
                        return out;
                    }
                }
            }
        }
        Some(_) => {
            out.warnings.push(format!("{label} has a `packages` key that is not an array; leaving it untouched"));
            return out;
        }
    }

    for d in declared {
        if !list.contains(d) {
            list.push(d.clone());
            out.added.push(d.clone());
        }
    }
    // The half that makes removal safe: an entry goes only if a previous run wrote it.
    // A hand-added copy of the same source is therefore *kept* — the two are
    // indistinguishable, and keeping the person's is the side that is not a surprise.
    let stale: Vec<String> = previously_managed
        .iter()
        .filter(|p| !declared.contains(p))
        .cloned()
        .collect();
    if !stale.is_empty() {
        list.retain(|p| !stale.contains(p));
        out.removed = stale;
    }
    out.managed = declared.to_vec();
    // Only write when the *set* actually changed. A hand-formatted `settings.json`
    // whose packages are already right must not be re-emitted (re-indented, keys
    // reordered) by a timer pass that changed nothing: the emitter sorts object keys,
    // so rewriting a person's file to say the same thing is a diff with no reason in
    // it. `managed` is still recorded, because that is what makes a later removal
    // possible at all.
    if out.added.is_empty() && out.removed.is_empty() {
        return out;
    }

    let mut top = kept_keys(&doc, &["packages"]);
    top.push(("packages".into(), string_array(list)));
    finish(existing, &object(top), &mut out);
    out
}

/// `web-search.json`: the declared keys are set, everything else in the file is copied
/// through, and a key the flake stops declaring is removed only if this tool put it
/// there.
///
/// The file is mutable by design — the extension persists a person's `/websearch` and
/// `/curator` choices into it — which is why the same provenance rule applies, and why
/// this is a copy into the home directory rather than a symlink onto the store: a write
/// through a symlink onto a read-only store path fails with `EROFS`, and a refusal that
/// only appears when someone presses a key is the failure shape
/// `crates/switch-gui/README.md` says a UI must not have.
pub fn merge_keys(existing: &str, declared: &Json, previously_managed: &[String], label: &str) -> ManagedFile {
    let mut out = ManagedFile::default();
    let Some(doc) = parse_partly_owned(existing, label, &mut out) else {
        return out;
    };
    let keys: Vec<(String, Json)> = match declared {
        Json::Obj(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => Vec::new(),
    };
    if existing.trim().is_empty() && keys.is_empty() {
        return out;
    }

    let declared_names: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
    let skip: Vec<&str> = declared_names.iter().map(String::as_str).collect();
    // Keys the file has that the flake does not name: keep, unless a previous run of
    // ours wrote them, in which case the flake has withdrawn them.
    let stale: Vec<String> = previously_managed
        .iter()
        .filter(|p| !declared_names.contains(p))
        .cloned()
        .collect();
    let mut top: Vec<(String, Json)> = Vec::new();
    for (k, v) in kept_keys(&doc, &skip) {
        if stale.contains(&k) {
            out.removed.push(k);
        } else {
            top.push((k, v));
        }
    }
    // Same rule as `merge_packages`: write only if a declared key is absent or holds a
    // different value, or a key of ours has to go. Everything else is formatting, and
    // reformatting a file the extension also writes is a diff nobody can explain.
    // Computed before `keys` moves into the document.
    let value_differs = keys.iter().any(|(k, v)| doc.get(k) != Some(v));
    out.added = declared_names
        .iter()
        .filter(|k| doc.get(k).is_none())
        .cloned()
        .collect();
    out.managed = declared_names;
    if !value_differs && out.removed.is_empty() {
        return out;
    }

    top.extend(keys);
    finish(existing, &object(top), &mut out);
    out
}

