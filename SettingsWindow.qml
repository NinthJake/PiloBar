import QtQuick
import QtQuick.Layouts
import Quickshell
import qs
import qs.widgets
import qs.settings

// Standalone settings window. The Settings singleton stays the single source of
// truth, so edits here update the bar live.
FloatingWindow {
    id: root

    readonly property var categories: [
        { key: "bar", label: "Bar", glyph: Theme.glyphLayout },
        { key: "theming", label: "Theming", glyph: Theme.glyphTheme },
        { key: "displays", label: "Displays", glyph: Theme.glyphMonitor },
        { key: "widgets", label: "Widgets", glyph: Theme.glyphApps },
        { key: "launcher", label: "Launcher", glyph: Theme.glyphSearch },
        { key: "calendar", label: "Clock / Calendar", glyph: Theme.glyphCalendar },
        { key: "system", label: "System", glyph: Theme.glyphBolt },
        { key: "advanced", label: "Advanced", glyph: Theme.glyphSettings }
    ]

    function categoryComponent(key) {
        if (key === "theming")
            return compTheming
        if (key === "displays")
            return compDisplays
        if (key === "widgets")
            return compWidgets
        if (key === "launcher")
            return compLauncher
        if (key === "calendar")
            return compCalendar
        if (key === "system")
            return compSystem
        if (key === "advanced")
            return compAdvanced
        return compBar
    }

    visible: SettingsApp.opened
    title: "Pilo Settings"
    screen: SettingsApp.targetScreen
    color: Theme.bg
    implicitWidth: 960
    implicitHeight: 660
    minimumSize: Qt.size(740, 460)

    RowLayout {
        anchors.fill: parent
        spacing: 0

        // ── sidebar ─────────────────────────────────────────
        Rectangle {
            Layout.preferredWidth: 224
            Layout.fillHeight: true
            color: Theme.withAlpha(Theme.line, 0.35)

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: 16
                spacing: 8

                Text {
                    text: "Pilo Settings"
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSize + 4
                    font.weight: Font.Bold
                    color: Theme.fg
                }

                TextField {
                    Layout.fillWidth: true
                    Layout.topMargin: 2
                    Layout.bottomMargin: 6
                    placeholder: "Search settings…"
                    text: SettingsApp.search
                    onTextChanged: {
                        if (SettingsApp.search !== text)
                            SettingsApp.search = text
                    }
                }

                Repeater {
                    model: root.categories

                    delegate: Rectangle {
                        id: categoryRow
                        required property var modelData

                        readonly property bool selected: SettingsApp.search.length === 0 && SettingsApp.category === categoryRow.modelData.key

                        Layout.fillWidth: true
                        implicitHeight: 36
                        radius: 7
                        color: categoryRow.selected ? Theme.withAlpha(Theme.teal, 0.9) : (categoryMouse.containsMouse ? Theme.withAlpha(Theme.steel, 0.22) : "transparent")

                        Behavior on color {
                            ColorAnimation { duration: Theme.durFast }
                        }

                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 12
                            anchors.rightMargin: 12
                            spacing: 10

                            Text {
                                Layout.preferredWidth: 16
                                horizontalAlignment: Text.AlignHCenter
                                text: categoryRow.modelData.glyph
                                font.family: Theme.iconFontFamily
                                font.pixelSize: 13
                                color: categoryRow.selected ? Theme.bg : Theme.subtext
                            }

                            Text {
                                Layout.fillWidth: true
                                text: categoryRow.modelData.label
                                font.family: Theme.fontFamily
                                font.pixelSize: Theme.fontSize
                                font.weight: categoryRow.selected ? Font.DemiBold : Font.Medium
                                color: categoryRow.selected ? Theme.bg : Theme.fg
                            }
                        }

                        MouseArea {
                            id: categoryMouse
                            anchors.fill: parent
                            hoverEnabled: true
                            onClicked: {
                                SettingsApp.search = ""
                                SettingsApp.category = categoryRow.modelData.key
                            }
                        }
                    }
                }

                Item { Layout.fillHeight: true }

                Text {
                    Layout.fillWidth: true
                    text: "Changes apply instantly."
                    wrapMode: Text.WordWrap
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.subtext
                }
            }
        }

        Rectangle {
            Layout.preferredWidth: 1
            Layout.fillHeight: true
            color: Theme.withAlpha(Theme.line, 0.85)
        }

        // ── content ─────────────────────────────────────────
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: "transparent"

            Flickable {
                id: flick
                anchors.fill: parent
                anchors.leftMargin: 28
                anchors.rightMargin: 28
                anchors.topMargin: 24
                anchors.bottomMargin: 24
                contentWidth: width
                contentHeight: contentColumn.implicitHeight + 20
                clip: true
                boundsBehavior: Flickable.StopAtBounds

                ColumnLayout {
                    id: contentColumn
                    width: flick.width
                    spacing: 18

                    Loader {
                        Layout.fillWidth: true
                        sourceComponent: SettingsApp.search.length > 0 ? compSearch : root.categoryComponent(SettingsApp.category)
                    }
                }
            }
        }
    }

    Tooltip {
        z: 1000
        visible: SettingsApp.tipVisible
        text: SettingsApp.tipText
        x: Math.max(8, Math.min(SettingsApp.tipX, parent.width - width - 8))
        y: Math.min(SettingsApp.tipY + 14, parent.height - height - 8)
    }

    Component { id: compBar; BarCategory {} }
    Component { id: compTheming; ThemingCategory {} }
    Component { id: compDisplays; DisplaysCategory {} }
    Component { id: compWidgets; WidgetsCategory {} }
    Component { id: compLauncher; LauncherCategory {} }
    Component { id: compCalendar; ClockCalendarCategory {} }
    Component { id: compSystem; SystemCategory {} }
    Component { id: compAdvanced; AdvancedCategory {} }
    Component { id: compSearch; SettingsSearch {} }
}