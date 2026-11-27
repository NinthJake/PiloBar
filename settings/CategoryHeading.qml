import QtQuick
import QtQuick.Layouts
import qs

ColumnLayout {
    id: root

    property string title: ""
    property string subtitle: ""

    Layout.fillWidth: true
    spacing: 5

    Text {
        Layout.fillWidth: true
        text: root.title
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontSize + 7
        font.weight: Font.Bold
        color: Theme.fg
    }

    Text {
        Layout.fillWidth: true
        visible: root.subtitle.length > 0
        text: root.subtitle
        wrapMode: Text.WordWrap
        lineHeight: 1.25
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontSize
        color: Theme.subtext
    }

    Rectangle {
        Layout.fillWidth: true
        Layout.topMargin: 8
        implicitHeight: 1
        color: Theme.withAlpha(Theme.line, 0.85)
    }
}