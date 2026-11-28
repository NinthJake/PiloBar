import QtQuick
import QtQuick.Layouts
import QtQuick.Controls
import qs

// Compact select: shows the current option and opens a list to pick another.
// The list is a Popup, so it renders above the settings Flickable instead of
// being clipped by it.
Item {
    id: root

    property var options: []
    property string value: ""
    property string placeholder: "—"

    signal selected(string key)

    implicitWidth: 140
    implicitHeight: 32

    readonly property var current: {
        for (let i = 0; i < options.length; i++) {
            if (options[i].key === value)
                return options[i]
        }
        return null
    }

    Rectangle {
        id: field
        anchors.fill: parent
        radius: 6
        color: Theme.withAlpha(Theme.line, 0.55)
        border.width: 1
        border.color: popup.visible ? Theme.steel : (fieldMouse.containsMouse ? Theme.withAlpha(Theme.steel, 0.6) : Theme.withAlpha(Theme.line, 0.85))

        Behavior on border.color {
            ColorAnimation { duration: Theme.durFast }
        }

        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 10
            anchors.rightMargin: 9
            spacing: 6

            Text {
                Layout.fillWidth: true
                text: root.current ? root.current.label : root.placeholder
                elide: Text.ElideRight
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontSizeSmall
                font.weight: Font.Medium
                color: Theme.fg
            }

            Text {
                text: Theme.glyphChevronDown
                font.family: Theme.iconFontFamily
                font.pixelSize: 11
                color: Theme.subtext
            }
        }

        MouseArea {
            id: fieldMouse
            anchors.fill: parent
            hoverEnabled: true
            onClicked: popup.visible ? popup.close() : popup.open()
        }
    }

    Popup {
        id: popup
        x: 0
        y: field.height + 4
        width: field.width
        padding: 4
        closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside

        enter: Transition {
            ParallelAnimation {
                NumberAnimation {
                    property: "opacity"
                    from: 0.0
                    to: 1.0
                    duration: Theme.durFast
                    easing.type: Easing.OutCubic
                }
                NumberAnimation {
                    property: "scale"
                    from: 0.92
                    to: 1.0
                    duration: Theme.durFast
                    easing.type: Easing.OutBack
                    easing.overshoot: 1.1
                }
            }
        }

        exit: Transition {
            ParallelAnimation {
                NumberAnimation {
                    property: "opacity"
                    from: 1.0
                    to: 0.0
                    duration: 100
                    easing.type: Easing.OutQuad
                }
                NumberAnimation {
                    property: "scale"
                    from: 1.0
                    to: 0.94
                    duration: 100
                    easing.type: Easing.InCubic
                }
            }
        }

        background: Rectangle {
            radius: 7
            color: Theme.withAlpha(Theme.bg, 0.98)
            border.width: 1
            border.color: Theme.line
        }

        contentItem: ListView {
            implicitHeight: Math.min(contentHeight, 240)
            clip: true
            model: root.options
            boundsBehavior: Flickable.StopAtBounds

            delegate: Rectangle {
                required property var modelData
                readonly property bool isCurrent: modelData.key === root.value

                width: ListView.view.width
                height: 30
                radius: 5
                color: isCurrent ? Theme.withAlpha(Theme.teal, 0.88) : (itemMouse.containsMouse ? Theme.withAlpha(Theme.steel, 0.22) : "transparent")

                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 10
                    anchors.right: parent.right
                    anchors.rightMargin: 10
                    anchors.verticalCenter: parent.verticalCenter
                    text: modelData.label
                    elide: Text.ElideRight
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSizeSmall
                    font.weight: isCurrent ? Font.DemiBold : Font.Normal
                    color: isCurrent ? Theme.bg : Theme.fg
                }

                MouseArea {
                    id: itemMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: {
                        root.selected(modelData.key)
                        popup.close()
                    }
                }
            }
        }
    }
}
