//! Desktop entries: loading, fuzzy search, launching.

use std::collections::HashMap;

use std::collections::BTreeMap;

use crate::model::{DesktopAction, DesktopApp};
use crate::settings::{LaunchSort, Usage};

#[derive(Default)]
pub struct LauncherData {
    pub apps: Vec<DesktopApp>,
}

impl LauncherData {
    pub fn load() -> Self {
        let mut apps = Vec::new();
        let mut dirs = Vec::new();
        for base in ["/usr/share/applications", "/usr/local/share/applications"] {
            dirs.push(base.to_string());
        }
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(format!("{home}/.local/share/applications"));
            dirs.push(format!(
                "{home}/.local/share/flatpak/exports/share/applications"
            ));
        }
        dirs.push("/var/lib/flatpak/exports/share/applications".into());
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) != Some("desktop") {
                    continue;
                }
                if let Some(app) = parse_desktop(&p) {
                    if !apps.iter().any(|a: &DesktopApp| a.id == app.id) {
                        apps.push(app);
                    }
                }
            }
        }
        apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Self { apps }
    }
}

fn parse_desktop(path: &std::path::Path) -> Option<DesktopApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut section = String::new();
    let mut name = String::new();
    let mut exec = String::new();
    let mut icon = String::new();
    let mut comment = String::new();
    let mut generic_name = String::new();
    let mut keywords = String::new();
    let mut terminal = false;
    let mut flatpak = None;
    let mut skip = false;
    let mut kind = String::new();
    let mut action_order: Vec<String> = Vec::new();
    let mut action_map: HashMap<String, (String, String, String)> = HashMap::new();

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if section == "Desktop Entry" {
            match k {
                "Name" if name.is_empty() => name = v.to_string(),
                "Exec" => exec = v.to_string(),
                "Icon" => icon = v.to_string(),
                "Comment" if comment.is_empty() => comment = v.to_string(),
                "GenericName" => generic_name = v.to_string(),
                "Keywords" => keywords = v.to_string(),
                "Terminal" => terminal = v == "true",
                "X-Flatpak" => flatpak = Some(v.to_string()),
                "NoDisplay" | "Hidden" => skip = skip || v == "true",
                "Type" => kind = v.to_string(),
                "Actions" => {
                    action_order = v
                        .split(';')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                _ => {}
            }
        } else if let Some(id) = section.strip_prefix("Desktop Action ") {
            let entry = action_map.entry(id.to_string()).or_default();
            match k {
                "Name" => entry.0 = v.to_string(),
                "Exec" => entry.1 = v.to_string(),
                "Icon" => entry.2 = v.to_string(),
                _ => {}
            }
        }
    }
    if skip || name.is_empty() || exec.is_empty() || (!kind.is_empty() && kind != "Application") {
        return None;
    }
    let mut actions = Vec::new();
    for id in action_order {
        if let Some((aname, aexec, aicon)) = action_map.remove(&id) {
            if !aexec.is_empty() {
                actions.push(DesktopAction {
                    id,
                    name: if aname.is_empty() {
                        "Action".into()
                    } else {
                        aname
                    },
                    exec: aexec,
                    icon: aicon,
                });
            }
        }
    }
    let id = path.file_name()?.to_string_lossy().to_string();
    Some(DesktopApp {
        id: id.clone(),
        name,
        exec,
        icon: if icon.is_empty() { id } else { icon },
        comment,
        generic_name,
        keywords,
        terminal,
        flatpak,
        actions,
    })
}

/// One char per char, so positions in the result index the original's
/// `chars()`.
fn fold(s: &str) -> Vec<char> {
    s.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

fn word_start(text: &[char], i: usize) -> bool {
    i == 0 || !text[i - 1].is_alphanumeric()
}

/// Where `needle` sits in `hay` as one run, preferring a word start.
fn find_run(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let mut at = (0..=hay.len() - needle.len()).filter(|&i| hay[i..].starts_with(needle));
    let first = at.next()?;
    if word_start(hay, first) {
        return Some(first);
    }
    Some(at.find(|&i| word_start(hay, i)).unwrap_or(first))
}

/// Fuzzy name match: the score (0..=1, higher is better) and the matched
/// `chars()` positions. The query as one run wins over scattered letters;
/// a prefix, word-boundary hits and consecutive runs score higher.
fn score_name(query: &str, name: &str) -> Option<(f32, Vec<usize>)> {
    let whole = fold(query.trim());
    let q: Vec<char> = whole.iter().copied().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some((0.5, Vec::new()));
    }
    let n = fold(name);
    let run_at = |needle: &[char]| find_run(&n, needle).map(|i| i..i + needle.len());
    let positions: Vec<usize> = match run_at(&whole).or_else(|| run_at(&q)) {
        Some(run) => run.filter(|&i| !n[i].is_whitespace()).collect(),
        None => {
            let mut found = Vec::with_capacity(q.len());
            for (i, c) in n.iter().enumerate() {
                if found.len() < q.len() && *c == q[found.len()] {
                    found.push(i);
                }
            }
            if found.len() < q.len() {
                return None;
            }
            found
        }
    };
    let start = positions[0];
    let span = (positions[positions.len() - 1] - start + 1) as f32;
    let density = (positions.len() as f32 / span).min(1.0);
    let (mut run, mut best_run) = (1usize, 1usize);
    for w in positions.windows(2) {
        run = if w[1] == w[0] + 1 { run + 1 } else { 1 };
        best_run = best_run.max(run);
    }
    let prefix = if start == 0 { 0.2 } else { 0.0 };
    let exact = if n.starts_with(&whole) { 0.15 } else { 0.0 };
    let boundary = if word_start(&n, start) { 0.1 } else { 0.0 };
    let run = best_run as f32 / q.len() as f32 * 0.1;
    let length = (1.0 - (n.len() as f32 - q.len() as f32) / 60.0).clamp(0.0, 1.0) * 0.05;
    let score = (density * 0.6 + prefix + exact + boundary + run + length).min(1.0);
    Some((score, positions))
}

/// The other fields (generic name, keywords, comment) match only whole
/// substrings, so a long description cannot collect scattered letters: every
/// word of the query has to appear. 1 when each starts a word, else 0.5.
fn score_text(query: &str, text: &str) -> Option<f32> {
    let hay = fold(text);
    let mut words = 0;
    let mut starts = 0;
    for word in query.split_whitespace() {
        let at = find_run(&hay, &fold(word))?;
        words += 1;
        starts += usize::from(word_start(&hay, at));
    }
    (words > 0).then_some(if starts == words { 1.0 } else { 0.5 })
}

/// An app that matched a query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub app: usize,
    /// Matched `chars()` positions in the name; empty when another field
    /// matched.
    pub matched: Vec<usize>,
}

/// The apps matching `query` (all of them for an empty one), best first. A
/// name match beats a generic-name match, which beats a keyword match, which
/// beats a comment match; the sort setting breaks ties.
pub fn search(
    apps: &[DesktopApp],
    query: &str,
    sort: LaunchSort,
    usage: &BTreeMap<String, Usage>,
) -> Vec<Match> {
    let stat = |id: &str| usage.get(app_key(id)).cloned().unwrap_or_default();
    let mut hits: Vec<(Match, u8, f32)> = Vec::new();
    for (app, a) in apps.iter().enumerate() {
        let hit = if let Some((s, matched)) = score_name(query, &a.name) {
            Some((matched, 3, s))
        } else {
            [&a.generic_name, &a.keywords, &a.comment]
                .into_iter()
                .zip([2u8, 1, 0])
                .find_map(|(text, tier)| Some((Vec::new(), tier, score_text(query, text)?)))
        };
        if let Some((matched, tier, s)) = hit {
            hits.push((Match { app, matched }, tier, s));
        }
    }
    hits.sort_by(|a, b| {
        let (x, y) = (&apps[a.0.app], &apps[b.0.app]);
        b.1.cmp(&a.1)
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| match sort {
                LaunchSort::Name => std::cmp::Ordering::Equal,
                LaunchSort::Recent => stat(&y.id).last.cmp(&stat(&x.id).last),
                LaunchSort::Frequent => stat(&y.id)
                    .count
                    .cmp(&stat(&x.id).count)
                    .then_with(|| stat(&y.id).last.cmp(&stat(&x.id).last)),
            })
            .then_with(|| x.name.to_lowercase().cmp(&y.name.to_lowercase()))
    });
    hits.into_iter().map(|h| h.0).collect()
}

/// An app's key in the usage and pin lists.
pub fn app_key(id: &str) -> &str {
    id.trim_end_matches(".desktop")
}

fn split_exec(exec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for c in exec.chars() {
        match c {
            '"' | '\'' if quote == Some(c) => {
                quote = None;
            }
            '"' | '\'' if quote.is_none() => quote = Some(c),
            c if c.is_whitespace() && quote.is_none() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    // Keep %c/%k (expanded by launch); drop the other field codes.
    out.retain(|s| !(s.starts_with('%') && s.len() == 2 && s != "%c" && s != "%k"));
    out
}

pub fn launch(app: &DesktopApp) {
    launch_exec(app, &app.exec, app.terminal);
}

/// Run one of an app's Desktop Entry actions (the taskbar's jump list).
pub fn launch_action(app: &DesktopApp, action: &DesktopAction) {
    launch_exec(app, &action.exec, app.terminal);
}

fn launch_exec(app: &DesktopApp, exec: &str, terminal: bool) {
    let mut argv = split_exec(exec);
    if argv.is_empty() {
        return;
    }
    // Field codes that stand alone (%c, %k) become the name/file.
    for a in &mut argv {
        if a == "%c" {
            *a = app.name.clone();
        } else if a == "%k" {
            *a = app.id.clone();
        }
    }
    let (prog, args) = if terminal {
        let term = if std::path::Path::new("/usr/bin/foot").exists() {
            "foot"
        } else {
            "kitty"
        };
        (term.to_string(), {
            let mut v = vec!["-e".to_string()];
            v.extend(argv);
            v
        })
    } else if argv[0] == "env" {
        let rest = argv[1..].to_vec();
        let mut i = 0;
        while i < rest.len() && rest[i].contains('=') && !rest[i].starts_with('-') {
            i += 1;
        }
        if i < rest.len() {
            (rest[i].clone(), rest[i + 1..].to_vec())
        } else {
            return;
        }
    } else {
        (argv[0].clone(), argv[1..].to_vec())
    };
    match std::process::Command::new(&prog)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("pilo: launch {prog}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, generic: &str, keywords: &str, comment: &str) -> DesktopApp {
        DesktopApp {
            id: format!("{name}.desktop"),
            name: name.into(),
            exec: "true".into(),
            icon: String::new(),
            comment: comment.into(),
            generic_name: generic.into(),
            keywords: keywords.into(),
            terminal: false,
            flatpak: None,
            actions: Vec::new(),
        }
    }

    fn found(apps: &[DesktopApp], query: &str) -> Vec<usize> {
        search(apps, query, LaunchSort::Name, &BTreeMap::new())
            .into_iter()
            .map(|m| m.app)
            .collect()
    }

    #[test]
    fn fuzzy_finds_subsequence_and_rejects_nonmatch() {
        let score = |q| score_name(q, "Firefox").map(|s| s.0);
        assert!(score("ffx").is_some());
        assert!(score("zzz").is_none());
        assert!(score("fire") > score("fox"));
    }

    #[test]
    fn matched_positions_are_char_indices_in_the_name() {
        let at = |q, name| score_name(q, name).unwrap().1;
        assert_eq!(at("fox", "Firefox"), [4, 5, 6]);
        assert_eq!(at("ffx", "Firefox"), [0, 4, 6]);
        assert_eq!(at("web br", "Web Browser"), [0, 1, 2, 4, 5]);
        // A word start wins over an earlier run inside a word.
        assert_eq!(at("er", "Server Error"), [7, 8]);
        // Multi-byte letters count as one, whatever their case.
        assert_eq!(at("öv", "Åke Översikt"), [4, 5]);
        assert_eq!(at("ÅKE", "Åke Översikt"), [0, 1, 2]);
        assert_eq!(at("i", "İz"), [0]);
    }

    #[test]
    fn name_beats_generic_name_beats_keywords_beats_comment() {
        let apps = [
            app("Alpha", "", "", "a web thing"),
            app("Beta", "", "internet;web;", ""),
            app("Gamma", "Web Browser", "", ""),
            app("Webby", "", "", ""),
        ];
        assert_eq!(found(&apps, "web"), [3, 2, 1, 0]);
    }

    #[test]
    fn a_browser_is_found_by_keyword_and_text_fields_need_whole_words() {
        let apps = [
            app("Falkon", "", "WWW;Browser;", ""),
            app("Notes", "", "", "Bring rows of words, search every record"),
        ];
        assert_eq!(found(&apps, "browser"), [0]);
        assert_eq!(found(&apps, "rows"), [0, 1]);
        assert_eq!(found(&apps, "brws"), Vec::<usize>::new());
    }

    #[test]
    fn exec_splits_quotes_and_drops_field_codes() {
        let v = split_exec("foot -e \"sh -c 'echo hi'\" %U");
        assert_eq!(v, vec!["foot", "-e", "sh -c 'echo hi'"]);
    }
}

#[cfg(test)]
mod flatpak_tests {
    use super::*;

    #[test]
    fn reads_x_flatpak_and_quit_action() {
        let path = std::env::temp_dir().join("pilo-flatpak-test.desktop");
        std::fs::write(
            &path,
            "[Desktop Entry]\nType=Application\nName=Test\nExec=test\nX-Flatpak=dev.example.Test\nActions=quit;\n\n[Desktop Action quit]\nName=Quit\nExec=test --quit\n",
        )
        .unwrap();
        let app = parse_desktop(&path).unwrap();
        assert_eq!(app.flatpak.as_deref(), Some("dev.example.Test"));
        assert_eq!(app.actions.len(), 1);
        assert_eq!(app.actions[0].name, "Quit");
        let _ = std::fs::remove_file(path);
    }
}
