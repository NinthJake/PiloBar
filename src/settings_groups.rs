//! The settings structure both the window and the sidebar are built on.
//!
//! Seven groups, each a page of the window (some with a few sub-pages shown
//! as tabs on the page heading) and an expandable section of the sidebar. The
//! sidebar keeps quick controls inline; deep editors (the widget layout, the
//! display settings, files and reset) are buttons that open the window on a
//! sub-page. One [`CONTROLS`] table says which group and sub-page holds each
//! labelled control; both searches read it, so they find the same things.

use crate::config::glyph;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Appearance,
    Bar,
    Clock,
    Launcher,
    Displays,
    System,
    Pilo,
}

/// A sub-page of a group (a tab in the window's page heading).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Palette,
    BarStyle,
    Motion,
    BarBehaviour,
    Layout,
    Clock,
    Launcher,
    Displays,
    System,
    Files,
    About,
}

impl Group {
    pub const ALL: [Group; 7] = [
        Group::Appearance,
        Group::Bar,
        Group::Clock,
        Group::Launcher,
        Group::Displays,
        Group::System,
        Group::Pilo,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|g| *g == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Group {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }

    pub fn title(self) -> &'static str {
        GROUPS[self.index()].0
    }

    pub fn subs(self) -> &'static [Page] {
        match self {
            Group::Appearance => &[Page::Palette, Page::BarStyle, Page::Motion],
            Group::Bar => &[Page::BarBehaviour, Page::Layout],
            Group::Clock => &[Page::Clock],
            Group::Launcher => &[Page::Launcher],
            Group::Displays => &[Page::Displays],
            Group::System => &[Page::System],
            Group::Pilo => &[Page::Files, Page::About],
        }
    }
}

impl Page {
    /// The tab label in the window's page heading.
    pub fn tab(self) -> &'static str {
        match self {
            Page::Palette => "Palette",
            Page::BarStyle => "Bar style",
            Page::Motion => "Motion",
            Page::BarBehaviour => "Behaviour",
            Page::Layout => "Layout",
            Page::Files => "Files & reset",
            Page::About => "About",
            Page::Clock => "Clock",
            Page::Launcher => "Launcher",
            Page::Displays => "Displays",
            Page::System => "System",
        }
    }

    /// The group that holds this page and its index among the group's subs.
    pub fn locate(self) -> (Group, usize) {
        for g in Group::ALL {
            if let Some(i) = g.subs().iter().position(|p| *p == self) {
                return (g, i);
            }
        }
        (Group::Appearance, 0)
    }
}

/// (title, glyph) per group, in `Group::ALL` order.
pub const GROUPS: [(&str, &str); 7] = [
    ("Appearance", glyph::THEME),
    ("Bar", glyph::LAYOUT),
    ("Clock & calendar", glyph::CALENDAR),
    ("Launcher", glyph::SEARCH),
    ("Displays", glyph::MONITOR),
    ("System", glyph::BOLT),
    ("Pilo", glyph::SETTINGS),
];

/// One labelled control and where it lives.
pub struct Control {
    pub label: &'static str,
    pub page: Page,
}

pub const CONTROLS: &[Control] = &[
    Control {
        label: "Palette",
        page: Page::Palette,
    },
    Control {
        label: "Theme",
        page: Page::Palette,
    },
    Control {
        label: "Chrome",
        page: Page::BarStyle,
    },
    Control {
        label: "Shape",
        page: Page::BarStyle,
    },
    Control {
        label: "Opacity",
        page: Page::BarStyle,
    },
    Control {
        label: "Rounding",
        page: Page::BarStyle,
    },
    Control {
        label: "Motion",
        page: Page::Motion,
    },
    Control {
        label: "Animations",
        page: Page::Motion,
    },
    Control {
        label: "Edge",
        page: Page::BarBehaviour,
    },
    Control {
        label: "Attach to screen edges",
        page: Page::BarBehaviour,
    },
    Control {
        label: "Auto-hide",
        page: Page::BarBehaviour,
    },
    Control {
        label: "Auto-hide delay",
        page: Page::BarBehaviour,
    },
    Control {
        label: "Float over windows",
        page: Page::BarBehaviour,
    },
    Control {
        label: "Widget layout",
        page: Page::Layout,
    },
    Control {
        label: "Widgets",
        page: Page::Layout,
    },
    Control {
        label: "Layout",
        page: Page::Layout,
    },
    Control {
        label: "Clock",
        page: Page::Clock,
    },
    Control {
        label: "24-hour clock",
        page: Page::Clock,
    },
    Control {
        label: "Bar shows",
        page: Page::Clock,
    },
    Control {
        label: "Short weekday",
        page: Page::Clock,
    },
    Control {
        label: "Week starts",
        page: Page::Clock,
    },
    Control {
        label: "Monday",
        page: Page::Clock,
    },
    Control {
        label: "Sunday",
        page: Page::Clock,
    },
    Control {
        label: "Week numbers",
        page: Page::Clock,
    },
    Control {
        label: "Swedish holidays",
        page: Page::Clock,
    },
    Control {
        label: "Holiday name in footer",
        page: Page::Clock,
    },
    Control {
        label: "Launcher",
        page: Page::Launcher,
    },
    Control {
        label: "Result order",
        page: Page::Launcher,
    },
    Control {
        label: "Sort results",
        page: Page::Launcher,
    },
    Control {
        label: "File search",
        page: Page::Launcher,
    },
    Control {
        label: "Displays",
        page: Page::Displays,
    },
    Control {
        label: "Monitors",
        page: Page::Displays,
    },
    Control {
        label: "Arrange",
        page: Page::Displays,
    },
    Control {
        label: "Resolution",
        page: Page::Displays,
    },
    Control {
        label: "Scale",
        page: Page::Displays,
    },
    Control {
        label: "Refresh rate",
        page: Page::Displays,
    },
    Control {
        label: "Identify",
        page: Page::Displays,
    },
    Control {
        label: "System",
        page: Page::System,
    },
    Control {
        label: "Power profile",
        page: Page::System,
    },
    Control {
        label: "Battery",
        page: Page::System,
    },
    Control {
        label: "Power saver",
        page: Page::System,
    },
    Control {
        label: "Balanced",
        page: Page::System,
    },
    Control {
        label: "Performance",
        page: Page::System,
    },
    Control {
        label: "Settings file",
        page: Page::Files,
    },
    Control {
        label: "Backup",
        page: Page::Files,
    },
    Control {
        label: "Restore",
        page: Page::Files,
    },
    Control {
        label: "Reset",
        page: Page::Files,
    },
    Control {
        label: "Version",
        page: Page::About,
    },
    Control {
        label: "About",
        page: Page::About,
    },
];

/// Controls whose label contains `query` (case-insensitive), best first.
pub fn search(query: &str) -> Vec<&'static Control> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    CONTROLS
        .iter()
        .filter(|c| c.label.to_lowercase().contains(&q))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_belongs_to_exactly_one_group() {
        for g in Group::ALL {
            for p in g.subs() {
                assert_eq!(p.locate().0, g);
            }
        }
        let total: usize = Group::ALL.iter().map(|g| g.subs().len()).sum();
        assert_eq!(total, 11);
    }

    #[test]
    fn search_finds_by_label_and_names_the_page() {
        assert!(search("disp").iter().any(|c| c.page == Page::Displays));
        assert!(search("res").iter().any(|c| c.page == Page::Displays));
        assert!(search("power").iter().any(|c| c.page == Page::System));
        assert!(search("").is_empty());
    }
}
