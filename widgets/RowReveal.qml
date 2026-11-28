import QtQuick
import qs

// Animates the row it sits in: a short fade with a small scale settle, delayed
// by `index` so a list or a settings page cascades instead of appearing at
// once. Place it as a child of the row it should animate.
//
//   tick: 0   never plays on its own (the owner calls play() when it is ready)
//   tick: 1   plays when the row is created
//   tick: n   replays every time the owner bumps the counter (e.g. a panel
//             opening), which re-reveals rows that already exist
//
// The row's `opacity` and `scale` are animated, so the row must not bind those
// itself. Scale is used rather than a translate so ListView/Column layout is
// never disturbed.
Item {
    id: root

    property int index: 0
    property int tick: 0
    property int stagger: 16
    property int maxDelay: 90
    property real fromScale: 0.97
    property Item target: parent

    visible: false
    width: 0
    height: 0

    function play() {
        if (!target)
            return
        reveal.stop()
        target.opacity = 0
        target.scale = fromScale
        delay.interval = Theme.motionOn ? Math.min(maxDelay, Math.max(0, index * stagger)) : 0
        delay.restart()
    }

    Component.onCompleted: {
        if (tick > 0) {
            play()
        } else if (target) {
            target.opacity = 1
            target.scale = 1
        }
    }

    onTickChanged: {
        if (tick > 0)
            play()
    }

    Timer {
        id: delay
        repeat: false
        onTriggered: reveal.restart()
    }

    ParallelAnimation {
        id: reveal
        NumberAnimation {
            target: root.target
            property: "opacity"
            to: 1
            duration: Theme.durFast
            easing.type: Easing.OutCubic
        }
        NumberAnimation {
            target: root.target
            property: "scale"
            to: 1
            duration: Theme.durMed
            easing.type: Easing.OutCubic
        }
    }
}

