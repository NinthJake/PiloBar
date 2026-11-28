import QtQuick
import QtQuick.Layouts
import Quickshell
import qs
import qs.widgets

ColumnLayout {
    id: root

    property string exportPath: ""
    property string importPath: ""
    property bool confirmReset: false

    readonly property string settingsDir: Settings.path.substring(0, Settings.path.lastIndexOf("/"))

    spacing: 10

    CategoryHeading {
        title: "Advanced"
        subtitle: "Settings file location, backups, and reset."
    }

    SettingRow {
        label: "Motion"
        hint: "How much the bar, panels and popups animate. Off snaps everything straight to its end state."

        Item { Layout.fillWidth: true }

        Segmented {
            options: [
                { key: "lively", label: "Lively" },
                { key: "subtle", label: "Subtle" },
                { key: "off", label: "Off" }
            ]
            value: Settings.motion
            onSelected: (key) => Settings.setMotion(key)
        }
    }

    SettingRow {
        label: "Settings file"
        hint: Settings.path

        Item { Layout.fillWidth: true }

        ActionButton {
            glyph: Theme.glyphFile
            label: "Open"
            onTriggered: Quickshell.execDetached(["xdg-open", Settings.path])
        }

        ActionButton {
            label: "Folder"
            onTriggered: Quickshell.execDetached(["xdg-open", root.settingsDir])
        }
    }

    SettingRow {
        label: "Export to"
        hint: "Copy the settings file to a path."

        TextField {
            Layout.fillWidth: true
            placeholder: "~/pilo-settings.json"
            onTextChanged: root.exportPath = text
        }

        ActionButton {
            label: "Export"
            enabled: root.exportPath.length > 0
            onTriggered: Settings.exportTo(root.exportPath)
        }
    }

    SettingRow {
        label: "Import from"
        hint: "Replace the current settings from a backup."

        TextField {
            Layout.fillWidth: true
            placeholder: "~/pilo-settings.json"
            onTextChanged: root.importPath = text
        }

        ActionButton {
            label: "Import"
            danger: true
            enabled: root.importPath.length > 0
            onTriggered: Settings.importFrom(root.importPath)
        }
    }

    SettingRow {
        visible: !root.confirmReset
        label: "Reset"
        hint: "Restore every bar setting to its default."

        Item { Layout.fillWidth: true }

        ActionButton {
            glyph: Theme.glyphRefresh
            label: "Reset to defaults"
            danger: true
            onTriggered: root.confirmReset = true
        }
    }

    Rectangle {
        visible: root.confirmReset
        Layout.fillWidth: true
        implicitHeight: 54
        radius: 8
        color: Theme.withAlpha(Theme.error, 0.1)
        border.width: 1
        border.color: Theme.withAlpha(Theme.error, 0.4)

        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 16
            anchors.rightMargin: 16
            spacing: 10

            Text {
                Layout.fillWidth: true
                text: "Reset every setting to its default?"
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSize + 1
                font.weight: Font.Medium
                color: Theme.fg
            }

            ActionButton {
                label: "Cancel"
                onTriggered: root.confirmReset = false
            }

            ActionButton {
                label: "Reset"
                danger: true
                onTriggered: {
                    Settings.resetAll()
                    root.confirmReset = false
                }
            }
        }
    }
}