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
        terminal,
        flatpak,
        actions,
    })
}

/// Fuzzy subsequence score: 0..=1, higher is better. Rewards a prefix,
/// word-boundary hits and consecutive runs.
fn score(query: &str, name: &str) -> Option<f32> {
    if query.is_empty() {
        return Some(0.5);
    }
    let q: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0.5);
    }
    let mut qi = 0usize;
    let mut first = None;
    let mut last: Option<usize> = None;
    let mut hits = 0usize;
    let mut consecutive = 0usize;
    let mut best_consecutive = 0usize;
    for (i, c) in n.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            if first.is_none() {
                first = Some(i);
            }
            if last == Some(i.saturating_sub(1)) {
                consecutive += 1;
                best_consecutive = best_consecutive.max(consecutive);
            } else {
                consecutive = 1;
            }
            last = Some(i);
            hits += 1;
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    let start = first.unwrap_or(0) as f32;
    let span = (last.unwrap_or(0) as f32 - start + 1.0).max(1.0);
    let density = hits as f32 / span;
    let prefix = if start == 0.0 { 0.2 } else { 0.0 };
    let exact = if name.to_lowercase().starts_with(&query.to_lowercase()) {
        0.15
    } else {
        0.0
    };
    let boundary = if start == 0.0
        || n.get(start as usize - 1)
            .is_some_and(|c| *c == ' ' || *c == '-' || *c == '_')
    {
        0.1
    } else {
        0.0
    };
    let run = best_consecutive as f32 / q.len() as f32 * 0.1;
    let length = (1.0 - (n.len() as f32 - q.len() as f32) / 60.0).clamp(0.0, 1.0) * 0.05;
    Some((density * 0.6 + prefix + exact + boundary + run + length).min(1.0))
}

pub fn search(
    apps: &[DesktopApp],
    query: &str,
    sort: LaunchSort,
    usage: &BTreeMap<String, Usage>,
) -> Vec<usize> {
    let key = |id: &str| id.trim_end_matches(".desktop").to_string();
    let stat = |id: &str| usage.get(&key(id)).cloned().unwrap_or_default();
    let mut hits: Vec<(usize, f32)> = Vec::new();
    for (i, a) in apps.iter().enumerate() {
        if let Some(s) = score(query, &a.name) {
            hits.push((i, s));
        } else if !query.is_empty() {
            if let Some(s) = score(query, &a.comment) {
                hits.push((i, s * 0.6));
            }
        }
    }
    hits.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| match sort {
                LaunchSort::Name => std::cmp::Ordering::Equal,
                LaunchSort::Recent => stat(&apps[b.0].id).last.cmp(&stat(&apps[a.0].id).last),
                LaunchSort::Frequent => stat(&apps[b.0].id)
                    .count
                    .cmp(&stat(&apps[a.0].id).count)
                    .then_with(|| stat(&apps[b.0].id).last.cmp(&stat(&apps[a.0].id).last)),
            })
            .then_with(|| {
                apps[a.0]
                    .name
                    .to_lowercase()
                    .cmp(&apps[b.0].name.to_lowercase())
            })
    });
    hits.into_iter().take(64).map(|(i, _)| i).collect()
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

    #[test]
    fn fuzzy_finds_subsequence_and_rejects_nonmatch() {
        assert!(score("ffx", "Firefox").is_some());
        assert!(score("zzz", "Firefox").is_none());
        assert!(score("fire", "Firefox").unwrap() > score("fox", "Firefox").unwrap());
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
