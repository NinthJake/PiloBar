import QtQuick
import qs

Item {
    id: root

    property string glyph: ""
    property color baseColor: Theme.muted
    property color hoverColor: Theme.teal
    property bool enabled: true

    signal clicked()

    implicitWidth: 26
    implicitHeight: 26
    opacity: root.enabled ? 1 : 0.35

    Rectangle {
        anchors.fill: parent
        radius: 5
        color: Theme.withAlpha(Theme.steel, (root.enabled && mouse.containsMouse) ? 0.25 : 0)
        scale: (root.enabled && mouse.pressed) ? 0.9 : ((root.enabled && mouse.containsMouse) ? 1.0 : 0.85)
        Behavior on color {
            ColorAnimation { duration: Theme.durFast }
        }
        Behavior on scale {
            NumberAnimation {
                duration: Theme.durFast
                easing.type: Theme.easeSpring
                easing.overshoot: 1.4
            }
        }
    }

    Text {
        anchors.centerIn: parent
        text: root.glyph
        font.family: Theme.iconFontFamily
        font.pixelSize: 12
        color: (root.enabled && mouse.containsMouse) ? root.hoverColor : root.baseColor
        scale: (root.enabled && mouse.pressed) ? 0.92 : 1.0
        Behavior on scale {
            NumberAnimation { duration: Theme.durFast; easing.type: Theme.ease }
        }
    }

    MouseArea {
        id: mouse
        anchors.fill: parent
        hoverEnabled: true
        enabled: root.enabled
        onClicked: root.clicked()
    }
}