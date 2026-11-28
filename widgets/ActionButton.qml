import QtQuick
import QtQuick.Layouts
import qs

Rectangle {
    id: root

    property string glyph: ""
    property string label: ""
    property bool danger: false

    signal triggered()

    implicitWidth: content.implicitWidth + 24
    implicitHeight: 32
    radius: 6
    opacity: root.enabled ? 1 : 0.4
    color: mouse.containsMouse ? Theme.withAlpha(root.danger ? Theme.error : Theme.steel, 0.25) : Theme.withAlpha(Theme.line, 0.45)
    border.width: 1
    border.color: mouse.containsMouse ? Theme.withAlpha(root.danger ? Theme.error : Theme.steel, 0.45) : Theme.withAlpha(Theme.line, 0.8)
    scale: (root.enabled && mouse.pressed) ? 0.96 : 1.0
    Behavior on color {
        ColorAnimation { duration: Theme.durFast }
    }
    Behavior on border.color {
        ColorAnimation { duration: Theme.durFast }
    }
    Behavior on scale {
        NumberAnimation {
            duration: mouse.pressed ? Math.round(80 * Theme.motionScale) : Theme.durFast
            easing.type: Theme.easeSpring
            easing.overshoot: 1.3
        }
    }

    RowLayout {
        id: content
        anchors.centerIn: parent
        spacing: 7

        Text {
            visible: root.glyph.length > 0
            text: root.glyph
            font.family: Theme.iconFontFamily
            font.pixelSize: 13
            color: root.danger ? Theme.error : Theme.fg
        }

        Text {
            text: root.label
            font.family: Theme.fontFamily
            font.pixelSize: Theme.fontSizeSmall
            font.weight: Font.Medium
            color: root.danger ? Theme.error : Theme.fg
        }
    }

    MouseArea {
        id: mouse
        anchors.fill: parent
        hoverEnabled: true
        onClicked: root.triggered()
    }
}
