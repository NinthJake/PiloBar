import QtQuick
import qs

Rectangle {
    id: root

    property alias text: input.text
    property string placeholder: ""

    signal accepted()

    implicitWidth: 200
    implicitHeight: 32
    radius: 6
    color: Theme.withAlpha(Theme.line, 0.55)
    border.width: 1
    border.color: input.activeFocus ? Theme.steel : Theme.withAlpha(Theme.line, 0.85)

    TextInput {
        id: input
        anchors.fill: parent
        anchors.leftMargin: 10
        anchors.rightMargin: 10
        verticalAlignment: TextInput.AlignVCenter
        color: Theme.fg
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontSizeSmall
        selectByMouse: true
        clip: true
        onAccepted: root.accepted()

        Text {
            anchors.verticalCenter: parent.verticalCenter
            visible: input.text.length === 0
            text: root.placeholder
            font: input.font
            color: Theme.subtext
        }
    }
}