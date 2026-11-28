import QtQuick
import qs

Rectangle {
    id: root

    // Whether this card's panel is currently open (true) or animating closed
    // (false). Default true for standalone uses; panels bind it to their open
    // state so they grow into place on spawn and shrink away on close.
    property bool open: true
    property int transformOriginEdge: Settings.edge === "top" ? Item.Top : Item.Bottom

    // Bumped on every open so rows inside the card can replay their reveal.
    property int openTick: 0

    property real _animScale: 0.88
    property real _animOpacity: 0

    color: Theme.withAlpha(Theme.bg, 0.94)
    radius: Theme.panelRadius
    border.color: Theme.line
    border.width: 1
    transformOrigin: root.transformOriginEdge
    scale: root._animScale
    opacity: root._animOpacity

    function playEnter() {
        exitAnim.stop()
        root._animScale = 0.88
        root._animOpacity = 0
        enterAnim.restart()
    }

    function playExit() {
        enterAnim.stop()
        exitAnim.restart()
    }

    onVisibleChanged: {
        if (visible && open)
            playEnter()
    }

    onOpenChanged: {
        if (open) {
            root.openTick++
            if (visible)
                playEnter()
        } else if (visible) {
            playExit()
        }
    }

    Component.onCompleted: {
        if (visible && open)
            playEnter()
    }

    ParallelAnimation {
        id: enterAnim
        NumberAnimation {
            target: root
            property: "_animScale"
            from: 0.88
            to: 1.0
            duration: Theme.durMed
            easing.type: Easing.OutBack
            easing.overshoot: 1.15
        }
        NumberAnimation {
            target: root
            property: "_animOpacity"
            from: 0.0
            to: 1.0
            duration: Theme.durFast
            easing.type: Easing.OutCubic
        }
    }

    ParallelAnimation {
        id: exitAnim
        NumberAnimation {
            target: root
            property: "_animScale"
            to: 0.90
            duration: Theme.durFast
            easing.type: Easing.InCubic
        }
        NumberAnimation {
            target: root
            property: "_animOpacity"
            to: 0.0
            duration: Theme.durFast
            easing.type: Easing.OutQuad
        }
    }

    // Consume clicks on empty card space so they don't reach the overlay's
    // dismiss-on-click backdrop behind it.
    MouseArea {
        anchors.fill: parent
    }
}
