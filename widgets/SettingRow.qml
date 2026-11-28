import QtQuick
import QtQuick.Layouts
import qs

// Label + hint on the left, a control slot on the right. Wrapped in a subtle
// surface card so each setting row is visually anchored and easy to scan.
// When `available` is false the row is dimmed, the control is disabled, and
// clicking it shows a tooltip with `disabledReason`.
Rectangle {
    id: root

    property string label: ""
    property string hint: ""
    property bool available: true
    property string disabledReason: ""
    default property alias controlData: controlSlot.data

    // Settings pages cascade: each row settles in after the one above it.
    readonly property bool isSettingRow: true
    property int revealIndex: 0

    Layout.fillWidth: true
    implicitHeight: Math.max(54, rowLayout.implicitHeight + 24)
    radius: 8
    color: Theme.withAlpha(Theme.line, root.available ? 0.28 : 0.14)
    border.width: 1
    border.color: Theme.withAlpha(Theme.line, root.available ? 0.65 : 0.35)

    RowLayout {
        id: rowLayout
        anchors.fill: parent
        anchors.leftMargin: 16
        anchors.rightMargin: 16
        anchors.topMargin: 12
        anchors.bottomMargin: 12
        spacing: 20

        ColumnLayout {
            Layout.preferredWidth: 320
            Layout.maximumWidth: 380
            Layout.alignment: Qt.AlignVCenter
            spacing: 4

            Text {
                Layout.fillWidth: true
                text: root.label
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSize + 1
                font.weight: Font.DemiBold
                color: root.available ? Theme.fg : Theme.withAlpha(Theme.subtext, 0.75)
                wrapMode: Text.WordWrap
            }

            Text {
                Layout.fillWidth: true
                visible: root.hint.length > 0
                text: root.hint
                wrapMode: Text.WordWrap
                lineHeight: 1.25
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSize
                color: root.available ? Theme.subtext : Theme.withAlpha(Theme.subtext, 0.5)
            }
        }

        RowLayout {
            id: controlSlot
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
            spacing: 10
            enabled: root.available
            opacity: root.available ? 1 : 0.4
        }
    }

    // Catches clicks on the disabled row and explains why it is unavailable.
    TapHandler {
        enabled: !root.available && root.disabledReason.length > 0
        onTapped: (eventPoint) => SettingsApp.showTip(root.disabledReason, eventPoint.scenePosition.x, eventPoint.scenePosition.y)
    }

    RowReveal {
        id: reveal
        target: root
    }

    // Count the rows above this one so the page reveals top to bottom. A
    // binding would not see siblings being added, so this runs once the page
    // has been built.
    Component.onCompleted: {
        let n = 0
        const p = root.parent
        if (p) {
            for (let i = 0; i < p.children.length; i++) {
                const c = p.children[i]
                if (c === root)
                    break
                if (c && c.isSettingRow === true)
                    n++
            }
        }
        reveal.index = n
        reveal.play()
    }
}


