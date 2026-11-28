import QtQuick
import QtQuick.Layouts
import qs
import qs.widgets

// Cross-category search: a static index of settings that jumps to the owning
// category when picked.
ColumnLayout {
    id: root

    readonly property var index: [
        { category: "bar", label: "Chrome", keywords: "shape flush centered islands attached capsule" },
        { category: "bar", label: "Shape", keywords: "rounded s-curve bevel concave inverted corner edge screen" },
        { category: "bar", label: "Rounding", keywords: "corner radius roundness curvature" },
        { category: "bar", label: "Attach to screen edges", keywords: "corner radius edge connect square merge flush" },
        { category: "bar", label: "Edge", keywords: "top bottom screen placement" },
        { category: "bar", label: "Opacity", keywords: "transparency alpha" },
        { category: "bar", label: "Auto-hide", keywords: "hide reveal hover slide edge delay timeout" },
        { category: "bar", label: "Over windows", keywords: "float overlay above windows reserve space" },
        { category: "bar", label: "Workspaces", keywords: "all occupied numbers" },
        { category: "theming", label: "Theme", keywords: "theme palette colours colors scheme appearance dark bar accent vague gruvbox frost everforest rose pine catppuccin dracula material nord terminal foot" },
        { category: "theming", label: "Hyprland look and feel", keywords: "hyprland hyprmod gaps border rounding blur animations compositor settings" },
        { category: "widgets", label: "Bar layout", keywords: "widgets arrange order move sections left center right" },
        { category: "displays", label: "Monitor arrangement", keywords: "displays monitors position left right drag identify order disable enable off" },
        { category: "displays", label: "Identify displays", keywords: "number id screen label which monitor" },
        { category: "displays", label: "Refresh rate and scale", keywords: "hz resolution monitor reset" },
        { category: "launcher", label: "Launcher sort", keywords: "name recent frequent order" },
        { category: "launcher", label: "File search", keywords: "plocate files scope" },
        { category: "calendar", label: "Time format", keywords: "clock 24h 12h am pm custom time seconds bar" },
        { category: "calendar", label: "Clock contents", keywords: "clock date day bar show display time" },
        { category: "calendar", label: "Date format", keywords: "date format clock bar preset custom" },
        { category: "calendar", label: "Day format", keywords: "day name full short monday mon" },
        { category: "calendar", label: "Holidays", keywords: "sweden dates calendar highlight" },
        { category: "calendar", label: "First day of week", keywords: "week start monday sunday calendar" },
        { category: "calendar", label: "Week numbers", keywords: "iso week number calendar row" },
        { category: "calendar", label: "Holiday name", keywords: "footer holiday name calendar" },
        { category: "system", label: "Power profile", keywords: "battery balanced performance powerprofilesctl" },
        { category: "advanced", label: "Motion", keywords: "animation animations transitions speed duration lively subtle off reduce motion spring" },
        { category: "advanced", label: "Settings file", keywords: "path export import backup reset defaults json" }
    ]

    function categoryLabel(key) {
        if (key === "bar") return "Bar"
        if (key === "theming") return "Theming"
        if (key === "displays") return "Displays"
        if (key === "widgets") return "Widgets"
        if (key === "launcher") return "Launcher"
        if (key === "calendar") return "Clock / Calendar"
        if (key === "system") return "System"
        if (key === "advanced") return "Advanced"
        return key
    }

    readonly property var results: {
        const q = SettingsApp.search.trim().toLowerCase()
        if (q.length === 0)
            return []
        let out = []
        for (let i = 0; i < root.index.length; i++) {
            const e = root.index[i]
            const hay = (e.label + " " + (e.keywords || "") + " " + root.categoryLabel(e.category)).toLowerCase()
            if (hay.indexOf(q) !== -1)
                out.push(e)
        }
        return out
    }

    spacing: 10

    CategoryHeading {
        title: "Search"
        subtitle: "\"" + SettingsApp.search + "\""
    }

    Text {
        Layout.fillWidth: true
        visible: root.results.length === 0
        text: "No settings match."
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontSize
        color: Theme.subtext
    }

    Repeater {
        model: root.results

        delegate: Rectangle {
            id: resultRow
            required property var modelData
            required property int index

            RowReveal {
                target: resultRow
                index: resultRow.index
                tick: 1
            }

            Layout.fillWidth: true
            implicitHeight: 44
            radius: 8
            color: resultMouse.containsMouse ? Theme.withAlpha(Theme.steel, 0.22) : Theme.withAlpha(Theme.line, 0.25)
            border.width: 1
            border.color: resultMouse.containsMouse ? Theme.withAlpha(Theme.steel, 0.5) : Theme.withAlpha(Theme.line, 0.65)

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 14
                anchors.rightMargin: 14
                spacing: 10

                Text {
                    Layout.fillWidth: true
                    text: resultRow.modelData.label
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSize
                    font.weight: Font.Medium
                    color: Theme.fg
                }

                Text {
                    text: root.categoryLabel(resultRow.modelData.category)
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.subtext
                }
            }

            MouseArea {
                id: resultMouse
                anchors.fill: parent
                hoverEnabled: true
                onClicked: SettingsApp.openAt(SettingsApp.targetScreen, resultRow.modelData.category)
            }
        }
    }
}