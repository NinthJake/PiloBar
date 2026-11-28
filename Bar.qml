import QtQuick
import QtQuick.Layouts
import QtQuick.Shapes
import Quickshell
import Quickshell.Hyprland
import Quickshell.Wayland
import qs
import qs.widgets
import qs.panels

PanelWindow {
    id: bar

    property var barScreen: null

    readonly property bool flush: Settings.chrome === "flush"
    readonly property bool centered: Settings.chrome === "centered"
    readonly property bool islands: Settings.chrome === "islands"

    // Custom chrome shapes (S-curve, Bevel) flare past the body on the docked
    // edge. They are always drawn; `attachEdges` only squares the docked
    // corners that sit on a left/right screen edge. `overhang` is how far the
    // shape reaches past the body; `sideInset` keeps the outer islands clear of
    // the screen edge so a flare toward the screen edge is not clipped.
    readonly property real shapeRadius: Math.min(Settings.rounding, Theme.barHeight / 2)
    readonly property real shapeDepth: bar.flush ? 0
        : (Settings.shape === "bevel" ? Theme.barHeight
        : (Settings.shape === "s-curve" ? bar.shapeRadius : 0))

    // How far the current shape reaches past the body. It follows the auto-hide
    // flourish, so the flare retracts while the bar slides away.
    readonly property real overhang: bar.shapeDepth * bar.flareClamped

    // Animated so a shape change glides the outer islands out of the way
    // instead of jumping them sideways.
    property real sideInset: (bar.islands && !Settings.attachEdges) ? bar.overhang : 0

    Behavior on sideInset {
        NumberAnimation {
            duration: Theme.durSlow
            easing.type: Easing.OutCubic
        }
    }

    // Chrome morph state:
    // - Flush <-> Centered uses the unified surface (`centeredBg`)
    //   which contracts or expands across the screen width.
    // - Flush <-> Islands (and Centered <-> Islands) uses the three physical
    //   island shapes themselves! In Flush mode each of the 3 islands extends
    //   all the way to the two seam points (`leftSeamX` and `rightSeamX`) with
    //   0 corner radius, forming one solid bar. When switching to Islands, the
    //   bar physically rips apart at the two seams (or sews back together when
    //   combining into Flush), with viscous necking and elastic snap recoil!
    property string prevChrome: Settings.chrome
    property bool chromeAnimating: false
    property bool splittingToIslands: false
    property bool flushIslandsTransition: false

    // 0.0 = fused together at the seams (Flush); 1.0 = ripped apart into
    // content-sized islands (Islands / Centered).
    property real ripProgress: Settings.chrome === "flush" ? 0.0 : 1.0

    Behavior on ripProgress {
        SequentialAnimation {
            // Brief viscous resistance phase while the seam stretches taut,
            // followed by an elastic snap when the seam rips (or sews shut)!
            NumberAnimation {
                duration: bar.durChrome + 80 * Theme.motionScale
                easing.type: Easing.InOutBack
                easing.overshoot: 1.15
            }
        }
    }

    readonly property int durChrome: Theme.durChrome
    readonly property int easeChrome: Easing.OutBack
    readonly property real overshootChrome: 0.85

    Timer {
        id: chromeAnimTimer
        interval: bar.durChrome + 40 + 90 * Theme.motionScale
        repeat: false
        onTriggered: {
            bar.chromeAnimating = false
            bar.splittingToIslands = false
            bar.flushIslandsTransition = false
            bar.prevChrome = Settings.chrome
        }
    }

    property real splitBounce: 1.0

    SequentialAnimation {
        id: splitPulse
        NumberAnimation {
            target: bar
            property: "splitBounce"
            from: 1.0
            to: 0.94
            duration: Math.round(95 * Theme.motionScale)
            easing.type: Easing.OutQuad
        }
        NumberAnimation {
            target: bar
            property: "splitBounce"
            from: 0.94
            to: 1.0
            duration: Theme.durGlide
            easing.type: Easing.OutBack
            easing.overshoot: 1.4
        }
    }

    Connections {
        target: Settings
        function onChromeChanged() {
            const from = bar.prevChrome
            const to = Settings.chrome
            bar.splittingToIslands = (to === "islands")
            bar.flushIslandsTransition = (from === "flush" && to === "islands") || (from === "islands" && to === "flush")
            bar.chromeAnimating = true
            splitPulse.restart()
            chromeAnimTimer.restart()
        }
    }

    readonly property bool onTop: Settings.edge === "top"
    readonly property int dockedOrigin: onTop ? Item.Top : Item.Bottom
    readonly property int leftDockedOrigin: (onTop ? Item.TopLeft : Item.BottomLeft)
    readonly property int rightDockedOrigin: (onTop ? Item.TopRight : Item.BottomRight)

    // Corner radius for a rounded corner. Corners that sit on a screen edge —
    // `docked` (top/bottom) or `side` (left/right) — stay square while the bar
    // is attached to the edges, and take the radius otherwise. Corners that
    // touch no screen edge always round.
    function cornerRadius(docked, side) {
        return (!Settings.attachEdges || (!docked && !side)) ? Settings.rounding : 0
    }

    function capsuleCornerRadius(docked, side) {
        return bar.flush ? 0 : bar.cornerRadius(docked, side)
    }

    // Effective radius for the three island blocks: scales with `ripProgress`
    // so corners stay square while fused at the seams in Flush and round out
    // as the bar rips apart into Islands.
    function islandCornerRadius(docked, side) {
        const t = Math.max(0, Math.min(1, bar.ripProgress))
        return bar.cornerRadius(docked, side) * t
    }

    // ── auto-hide ───────────────────────────────────────────
    // When enabled the bar slides off its docked edge and reappears when the
    // pointer touches that edge (see `revealTrigger` below).
    readonly property bool autoHide: Settings.autoHide
    property bool barHidden: false

    readonly property bool hiddenNow: bar.autoHide && bar.barHidden

    // Float the bar over windows (no reserved strip) instead of pushing windows
    // down. Works with or without auto-hide.
    readonly property bool overlayWindows: Settings.overWindows

    // Offset from the docked edge; negative slides the bar fully off-screen.
    property real slide: hiddenNow ? -(Theme.barHeight + 2) : 0

    Behavior on slide {
        NumberAnimation {
            // Slips away a little quicker than it comes back, so the reveal can
            // land with its own flourish.
            duration: bar.hiddenNow ? Theme.durMed : Theme.durSlide
            easing.type: bar.hiddenNow ? Easing.InCubic : Theme.ease
        }
    }

    // Auto-hide flourish: the chrome's flare — the S-curve cove / Bevel flare —
    // collapses as the bar slides off its edge and blooms back with a slight
    // overshoot when it returns. 1 = the configured shape, 0 = flattened.
    property real hideFlare: hiddenNow ? 0 : 1

    Behavior on hideFlare {
        NumberAnimation {
            duration: bar.hiddenNow ? Theme.durFast : Theme.durReveal
            easing.type: bar.hiddenNow ? Easing.InCubic : Easing.OutBack
            easing.overshoot: bar.hiddenNow ? 1.0 : 1.15
        }
    }

    readonly property real flareClamped: Math.max(0, Math.min(1.2, bar.hideFlare))

    function reveal() {
        bar.barHidden = false
        hideTimer.stop()
    }

    function scheduleHide() {
        if (!bar.autoHide || Panels.active !== "" || barHover.hovered)
            return
        hideTimer.restart()
    }

    // Space the bar occupies on the anchored edge. The popup overlay stops at
    // this so it never covers the bar.
    readonly property int strip: Theme.barHeight

    // Where the bar window sits on the screen. Used to place the popup
    // overlay's cards under the right widget.
    readonly property real barOriginX: 0
    readonly property real barOriginY: onTop ? 0 : (screen.height - Theme.barHeight)

    // Widget that opened the current panel, in bar-local coordinates. Panels
    // opened via IPC (no widget) center on the screen.
    readonly property real anchorCenterX: Panels.anchorValid ? (Panels.anchorX + Panels.anchorW / 2) : (bar.screen.width / 2)

    // Left and right groups must stop before the centered group so a long
    // section cannot run under the workspaces. Overflow is clipped.
    readonly property real effectiveWidth: bar.width > 0 ? bar.width : (bar.screen ? bar.screen.width : 0)
    readonly property real maxSideWidth: Math.max(0, (bar.effectiveWidth - centerGroup.width) / 2 - 6 - bar.sideInset)

    // Identify overlay (settings app -> Displays).
    readonly property string identifyName: {
        const mon = Hyprland.monitorFor(bar.screen)
        return mon ? mon.name : ""
    }
    readonly property int identifyId: Displays.idFor(bar.identifyName)
    readonly property string identifyResolution: {
        const mon = Displays.monitorByName(bar.identifyName)
        return mon ? (mon.width + "x" + mon.height) : ""
    }

    function clampX(value, w) {
        return Math.round(Math.max(8, Math.min(bar.screen.width - w - 8, value)))
    }

    function clampY(value, h) {
        return Math.round(Math.max(8, Math.min(bar.screen.height - h - 8, value)))
    }

    function panelX(w) {
        return bar.clampX(bar.barOriginX + bar.anchorCenterX - w / 2, w)
    }

    function panelY(h) {
        return bar.onTop ? 6 : bar.clampY(bar.barOriginY - h - 6, h)
    }

    // Layout keys from Settings -> widget components. Components are declared
    // below; their screens bind to this bar.
    function componentFor(key) {
        if (key === "launcher")
            return compLauncher
        if (key === "taskbar")
            return compTaskbar
        if (key === "workspaces")
            return compWorkspaces
        if (key === "clock")
            return compClock
        if (key === "network")
            return compNetwork
        if (key === "sound")
            return compSound
        if (key === "settings")
            return compSettings
        if (key === "spacer")
            return compSpacer
        return null
    }

    screen: barScreen
    color: "transparent"
    implicitHeight: Theme.barHeight
    exclusiveZone: (hiddenNow || bar.overlayWindows) ? -1 : Theme.barHeight
    mask: bar.centered ? centeredMask : null

    anchors {
        top: onTop
        bottom: !onTop
        left: true
        right: true
    }

    margins {
        top: onTop ? slide : 0
        bottom: onTop ? 0 : slide
        left: 0
        right: 0
    }

    WlrLayershell.layer: WlrLayer.Top
    WlrLayershell.namespace: "pilo-bar"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    HoverHandler {
        id: barHover
        onHoveredChanged: {
            if (hovered)
                bar.reveal()
            else
                bar.scheduleHide()
        }
    }

    Timer {
        id: hideTimer
        interval: Settings.autoHideDelay
        onTriggered: {
            if (bar.autoHide && Panels.active === "" && !barHover.hovered)
                bar.barHidden = true
        }
    }

    Connections {
        target: Settings
        function onAutoHideChanged() {
            if (!Settings.autoHide)
                bar.reveal()
        }
    }

    Connections {
        target: Panels
        function onActiveChanged() {
            if (Panels.active === "")
                bar.scheduleHide()
            else
                bar.reveal()
        }
    }

    // Thin strip on the docked edge that reveals the bar while it is hidden.
    PanelWindow {
        id: revealTrigger
        screen: bar.screen
        visible: bar.hiddenNow
        color: "transparent"
        exclusiveZone: -1

        anchors {
            top: bar.onTop
            bottom: !bar.onTop
            left: true
            right: true
        }

        implicitHeight: 2

        WlrLayershell.layer: WlrLayer.Top
        WlrLayershell.namespace: "pilo-trigger"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

        MouseArea {
            anchors.fill: parent
            hoverEnabled: true
            onEntered: bar.reveal()
        }
    }

    // ── background ──────────────────────────────────────────
    // Flush bottom/top 2px border rule. In Flush it spans the full width;
    // when morphing to Centered or Islands it contracts inward and fades out.
    Rectangle {
        id: flushRule
        visible: bar.flush || (bar.chromeAnimating && bar.prevChrome === "flush")
        opacity: bar.flush ? 1.0 : 0.0
        anchors.horizontalCenter: parent.horizontalCenter
        width: bar.flush ? parent.width : (rightGroup.x + rightGroup.width - leftGroup.x)
        anchors.bottom: bar.onTop ? parent.bottom : undefined
        anchors.top: bar.onTop ? undefined : parent.top
        height: 2
        color: Theme.line

        Behavior on opacity {
            NumberAnimation {
                duration: Theme.durMed
                easing.type: Easing.OutCubic
            }
        }
        Behavior on width {
            NumberAnimation {
                duration: bar.durChrome
                easing.type: bar.easeChrome
                easing.overshoot: bar.overshootChrome
            }
        }
    }

    // Physical rip/sew geometry for Flush <-> Islands:
    // Each island's inner edge is interpolated by `ripProgress` between the
    // natural island boundary (1.0) and the midpoint seam where the islands
    // meet in Flush mode (0.0). As `ripProgress` passes through 0..0.55, a
    // stretching viscous "neck" (plus stitched threads) pulls tight at both
    // seams before snapping apart!
    readonly property real leftIslandBaseW: Math.min(leftRow.implicitWidth + (bar.islands ? 12 : 16), bar.maxSideWidth)
    readonly property real centerIslandBaseW: centerRow.implicitWidth + (bar.islands ? 12 : 16)
    readonly property real rightIslandBaseW: Math.min(rightRow.implicitWidth + (bar.islands ? 12 : 16), bar.maxSideWidth)

    readonly property real centerIslandBaseX: Math.round((bar.effectiveWidth - bar.centerIslandBaseW) / 2)
    readonly property real rightIslandBaseX: bar.effectiveWidth - bar.rightIslandBaseW - bar.sideInset

    readonly property real leftSeamX: Math.round((bar.leftIslandBaseW + bar.centerIslandBaseX) / 2)
    readonly property real rightSeamX: Math.round((bar.centerIslandBaseX + bar.centerIslandBaseW + bar.rightIslandBaseX) / 2)

    // The three island fills are active whenever in Islands mode OR during a
    // Flush <-> Islands rip/sew transition (including once settled in Flush if
    // transitioning directly between Flush and Islands).
    readonly property bool showIslandFills: bar.islands || bar.flushIslandsTransition
    readonly property bool showUnifiedCapsule: (bar.flush || bar.centered || (bar.chromeAnimating && !bar.flushIslandsTransition)) && !bar.flushIslandsTransition

    // Viscous tension necks + criss-cross sewing stitches at the two seam points.
    // Visible during Flush <-> Islands while the two sides are ripping apart
    // or sewing back together (`ripProgress` between 0 and 0.72).
    readonly property real seamTension: Math.max(0, Math.min(1, 1.0 - (bar.ripProgress / 0.72)))
    readonly property real leftRippedGap: Math.max(0, centerShape.x - (leftShape.x + leftShape.width))
    readonly property real rightRippedGap: Math.max(0, rightShape.x - (centerShape.x + centerShape.width))

    // Left seam concave liquid-tear meniscus + criss-cross sewing threads
    Item {
        id: leftSeamTendrils
        visible: bar.flushIslandsTransition && bar.seamTension > 0.01 && bar.leftRippedGap > 0.5
        x: leftShape.x + leftShape.width - 8
        y: 0
        width: bar.leftRippedGap + 16
        height: Theme.barHeight

        readonly property real waist: Math.max(1.5, Theme.barHeight * Math.pow(bar.seamTension, 2.2))
        readonly property real midX: width / 2
        readonly property real midY: height / 2

        // Concave hourglass meniscus that pinches down to a thin waist in the
        // middle before snapping apart!
        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer

            ShapePath {
                strokeWidth: -1
                fillColor: Theme.withAlpha(Theme.bg, Settings.opacity)
                PathSvg {
                    path: {
                        const W = leftSeamTendrils.width
                        const H = leftSeamTendrils.height
                        const mx = leftSeamTendrils.midX
                        const my = leftSeamTendrils.midY
                        const hw = leftSeamTendrils.waist / 2
                        return "M 0 0 Q " + mx + " " + (my - hw) + " " + W + " 0"
                             + " L " + W + " " + H
                             + " Q " + mx + " " + (my + hw) + " 0 " + H + " Z"
                    }
                }
            }
        }

        // Criss-crossing sewing threads across the seam that pull taut and snap
        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer
            opacity: bar.seamTension

            ShapePath {
                strokeWidth: 1.6
                strokeColor: Theme.withAlpha(Theme.teal, 0.75)
                fillColor: "transparent"
                PathSvg {
                    path: {
                        const W = leftSeamTendrils.width
                        const H = leftSeamTendrils.height
                        return "M 2 5 L " + (W - 2) + " " + (H - 5)
                             + " M 2 " + (H - 5) + " L " + (W - 2) + " 5"
                             + " M 0 " + (H / 2) + " L " + W + " " + (H / 2)
                    }
                }
            }
        }
    }

    // Right seam concave liquid-tear meniscus + criss-cross sewing threads
    Item {
        id: rightSeamTendrils
        visible: bar.flushIslandsTransition && bar.seamTension > 0.01 && bar.rightRippedGap > 0.5
        x: centerShape.x + centerShape.width - 8
        y: 0
        width: bar.rightRippedGap + 16
        height: Theme.barHeight

        readonly property real waist: Math.max(1.5, Theme.barHeight * Math.pow(bar.seamTension, 2.2))
        readonly property real midX: width / 2
        readonly property real midY: height / 2

        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer

            ShapePath {
                strokeWidth: -1
                fillColor: Theme.withAlpha(Theme.bg, Settings.opacity)
                PathSvg {
                    path: {
                        const W = rightSeamTendrils.width
                        const H = rightSeamTendrils.height
                        const mx = rightSeamTendrils.midX
                        const my = rightSeamTendrils.midY
                        const hw = rightSeamTendrils.waist / 2
                        return "M 0 0 Q " + mx + " " + (my - hw) + " " + W + " 0"
                             + " L " + W + " " + H
                             + " Q " + mx + " " + (my + hw) + " 0 " + H + " Z"
                    }
                }
            }
        }

        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer
            opacity: bar.seamTension

            ShapePath {
                strokeWidth: 1.6
                strokeColor: Theme.withAlpha(Theme.teal, 0.75)
                fillColor: "transparent"
                PathSvg {
                    path: {
                        const W = rightSeamTendrils.width
                        const H = rightSeamTendrils.height
                        return "M 2 5 L " + (W - 2) + " " + (H - 5)
                             + " M 2 " + (H - 5) + " L " + (W - 2) + " 5"
                             + " M 0 " + (H / 2) + " L " + W + " " + (H / 2)
                    }
                }
            }
        }
    }

    // Unified bar surface for Flush and Centered chrome. In Flush it spans the
    // full screen width (`0 .. effectiveWidth`); in Centered it wraps the three
    // grouped sections (`leftGroup.x .. rightGroup.x + rightGroup.width`).
    // It is one shape (not a rounded rectangle plus a shaped one), so changing
    // Shape morphs this surface in place: `rounded` is the same silhouette with
    // the cove/bevel flare collapsed to zero.
    BarShape {
        id: centeredBg
        visible: bar.showUnifiedCapsule
        opacity: (bar.flush || bar.centered) ? 1.0 : 0.0
        anchors.verticalCenter: parent.verticalCenter
        height: Theme.barHeight
        x: bar.flush ? 0 : leftGroup.x
        width: bar.flush ? bar.effectiveWidth : Math.max(0, (rightGroup.x + rightGroup.width) - leftGroup.x)
        shape: bar.flush ? "rounded" : Settings.shape
        radius: bar.flush ? 0 : bar.shapeRadius
        flare: bar.flareClamped
        onTop: bar.onTop
        shapeLeftDocked: !bar.flush
        shapeRightDocked: !bar.flush
        topLeftRadius: bar.capsuleCornerRadius(bar.onTop, false)
        topRightRadius: bar.capsuleCornerRadius(bar.onTop, false)
        bottomLeftRadius: bar.capsuleCornerRadius(!bar.onTop, false)
        bottomRightRadius: bar.capsuleCornerRadius(!bar.onTop, false)
        color: Theme.withAlpha(Theme.bg, Settings.opacity)

        Behavior on x {
            enabled: bar.chromeAnimating && !bar.splittingToIslands && !bar.flushIslandsTransition
            NumberAnimation {
                duration: bar.durChrome
                easing.type: bar.easeChrome
                easing.overshoot: bar.overshootChrome
            }
        }
        Behavior on width {
            enabled: bar.chromeAnimating && !bar.splittingToIslands && !bar.flushIslandsTransition
            NumberAnimation {
                duration: bar.durChrome
                easing.type: bar.easeChrome
                easing.overshoot: bar.overshootChrome
            }
        }
        Behavior on opacity {
            NumberAnimation {
                duration: bar.splittingToIslands ? Theme.durFast : Theme.durMed
                easing.type: Easing.OutCubic
            }
        }
    }

    // In centered mode only the capsule is clickable; the empty sides pass
    // clicks through to whatever is behind the bar.
    Region {
        id: centeredMask
        shape: RegionShape.Rect
        x: centeredBg.x
        y: centeredBg.y
        width: centeredBg.width
        height: centeredBg.height
    }

    // ── left ────────────────────────────────────────────────
    // Left island background. During Flush <-> Islands its right edge stretches
    // all the way to `leftSeamX` when `ripProgress == 0` and rips back to
    // `leftGroup.width` as `ripProgress -> 1` with an OutBack spring snap.
    BarShape {
        id: leftShape
        visible: bar.showIslandFills
        transformOrigin: Settings.attachEdges ? bar.leftDockedOrigin : bar.dockedOrigin
        scale: bar.splitBounce
        anchors.verticalCenter: parent.verticalCenter
        height: Theme.barHeight
        x: leftGroup.x * Math.max(0, Math.min(1, bar.ripProgress))
        width: Math.max(leftGroup.width * 0.9, leftGroup.width + (1.0 - bar.ripProgress) * Math.max(0, bar.leftSeamX - leftGroup.width))
        shape: Settings.shape
        radius: bar.shapeRadius * Math.max(0, Math.min(1, bar.ripProgress))
        flare: bar.flareClamped
        onTop: bar.onTop
        topLeftRadius: bar.islandCornerRadius(bar.onTop, true)
        topRightRadius: bar.islandCornerRadius(bar.onTop, false)
        bottomLeftRadius: bar.islandCornerRadius(!bar.onTop, true)
        bottomRightRadius: bar.islandCornerRadius(!bar.onTop, false)
        shapeLeftDocked: !Settings.attachEdges && bar.ripProgress > 0.05
        shapeRightDocked: bar.ripProgress > 0.05
        color: Theme.withAlpha(Theme.bg, Settings.opacity)
    }

    Rectangle {
        id: leftGroup
        x: bar.centered ? (centerGroup.x - width - 4) : bar.sideInset
        anchors.verticalCenter: parent.verticalCenter
        width: bar.centered ? (leftRow.implicitWidth + 16) : bar.leftIslandBaseW
        height: Theme.barHeight
        transformOrigin: (!bar.centered && Settings.attachEdges) ? bar.leftDockedOrigin : bar.dockedOrigin
        scale: bar.splitBounce
        color: "transparent"
        clip: true

        Behavior on x {
            NumberAnimation {
                duration: bar.durChrome
                easing.type: bar.easeChrome
                easing.overshoot: bar.overshootChrome
            }
        }
        Behavior on width {
            NumberAnimation {
                duration: Theme.durMed
                easing.type: Easing.OutCubic
            }
        }

        Row {
            id: leftRow
            anchors.verticalCenter: parent.verticalCenter
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: 8
            anchors.rightMargin: 8
            spacing: 4

            Repeater {
                model: Settings.sectionList("left")
                delegate: Loader {
                    required property string modelData
                    sourceComponent: bar.componentFor(modelData)
                }
            }
        }
    }

    // ── center ──────────────────────────────────────────────
    // Center island background. When `ripProgress == 0` (Flush), it spans from
    // `leftSeamX` to `rightSeamX`, fusing seamlessly with the left and right
    // islands. As `ripProgress -> 1`, both edges rip inward toward the center
    // workspace group and snap with an elastic rebound.
    BarShape {
        id: centerShape
        visible: bar.showIslandFills
        transformOrigin: bar.dockedOrigin
        scale: bar.splitBounce
        anchors.verticalCenter: parent.verticalCenter
        height: Theme.barHeight
        x: Math.min(centerGroup.x + 6, centerGroup.x - (1.0 - bar.ripProgress) * Math.max(0, centerGroup.x - bar.leftSeamX))
        width: Math.max(centerGroup.width * 0.9, (centerGroup.x + centerGroup.width + (1.0 - bar.ripProgress) * Math.max(0, bar.rightSeamX - (centerGroup.x + centerGroup.width))) - x)
        shape: Settings.shape
        radius: bar.shapeRadius * Math.max(0, Math.min(1, bar.ripProgress))
        flare: bar.flareClamped
        onTop: bar.onTop
        topLeftRadius: bar.islandCornerRadius(bar.onTop, false)
        topRightRadius: bar.islandCornerRadius(bar.onTop, false)
        bottomLeftRadius: bar.islandCornerRadius(!bar.onTop, false)
        bottomRightRadius: bar.islandCornerRadius(!bar.onTop, false)
        shapeLeftDocked: bar.ripProgress > 0.05
        shapeRightDocked: bar.ripProgress > 0.05
        color: Theme.withAlpha(Theme.bg, Settings.opacity)
    }

    Rectangle {
        id: centerGroup
        x: Math.round((parent.width - width) / 2)
        anchors.verticalCenter: parent.verticalCenter
        width: bar.centerIslandBaseW
        height: Theme.barHeight
        transformOrigin: bar.dockedOrigin
        scale: bar.splitBounce
        color: "transparent"

        Behavior on width {
            NumberAnimation {
                duration: Theme.durMed
                easing.type: Easing.OutCubic
            }
        }

        Row {
            id: centerRow
            anchors.centerIn: parent
            spacing: 4

            Repeater {
                model: Settings.sectionList("center")
                delegate: Loader {
                    required property string modelData
                    sourceComponent: bar.componentFor(modelData)
                }
            }
        }
    }

    // ── right ───────────────────────────────────────────────
    // Right island background. Its left edge reaches `rightSeamX` when
    // `ripProgress == 0` and rips outward to `rightGroup.x` as `ripProgress -> 1`.
    BarShape {
        id: rightShape
        visible: bar.showIslandFills
        transformOrigin: Settings.attachEdges ? bar.rightDockedOrigin : bar.dockedOrigin
        scale: bar.splitBounce
        anchors.verticalCenter: parent.verticalCenter
        height: Theme.barHeight
        x: Math.min(rightGroup.x + 6, rightGroup.x - (1.0 - bar.ripProgress) * Math.max(0, rightGroup.x - bar.rightSeamX))
        width: Math.max(rightGroup.width * 0.9, (bar.effectiveWidth - (bar.sideInset * Math.max(0, Math.min(1, bar.ripProgress)))) - x)
        shape: Settings.shape
        radius: bar.shapeRadius * Math.max(0, Math.min(1, bar.ripProgress))
        flare: bar.flareClamped
        onTop: bar.onTop
        topLeftRadius: bar.islandCornerRadius(bar.onTop, false)
        topRightRadius: bar.islandCornerRadius(bar.onTop, true)
        bottomLeftRadius: bar.islandCornerRadius(!bar.onTop, false)
        bottomRightRadius: bar.islandCornerRadius(!bar.onTop, true)
        shapeLeftDocked: bar.ripProgress > 0.05
        shapeRightDocked: !Settings.attachEdges && bar.ripProgress > 0.05
        color: Theme.withAlpha(Theme.bg, Settings.opacity)
    }

    Rectangle {
        id: rightGroup
        x: bar.centered ? (centerGroup.x + centerGroup.width + 4) : (parent.width - width - bar.sideInset)
        anchors.verticalCenter: parent.verticalCenter
        width: bar.centered ? (rightRow.implicitWidth + 16) : bar.rightIslandBaseW
        height: Theme.barHeight
        transformOrigin: (!bar.centered && Settings.attachEdges) ? bar.rightDockedOrigin : bar.dockedOrigin
        scale: bar.splitBounce
        color: "transparent"
        clip: true

        Behavior on x {
            NumberAnimation {
                duration: bar.durChrome
                easing.type: bar.easeChrome
                easing.overshoot: bar.overshootChrome
            }
        }
        Behavior on width {
            NumberAnimation {
                duration: Theme.durMed
                easing.type: Easing.OutCubic
            }
        }

        Row {
            id: rightRow
            anchors.verticalCenter: parent.verticalCenter
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: 8
            anchors.rightMargin: 8
            spacing: 2

            Repeater {
                model: Settings.sectionList("right")
                delegate: Loader {
                    required property string modelData
                    sourceComponent: bar.componentFor(modelData)
                }
            }
        }
    }

    // ── popup overlay ───────────────────────────────────────
    // One full-screen layer surface per screen hosts the anchored panels.
    // This avoids xdg_popup focus grabs, which under Hyprland dismissed the
    // panel on the first click instead of letting the widgets receive it.
    PanelWindow {
        id: popupOverlay
        screen: bar.screen
        visible: Panels.displayedScreen === bar.screen && Panels.displayed !== "" && (Panels.displayed !== "launcher" || Panels.launcherAnchored)
        color: "transparent"
        exclusiveZone: -1
        focusable: true

        anchors {
            top: true
            bottom: true
            left: true
            right: true
        }

        // Leave the bar's strip uncovered so the bar stays clickable while a
        // panel is open.
        margins {
            top: bar.onTop ? bar.strip : 0
            bottom: bar.onTop ? 0 : bar.strip
            left: 0
            right: 0
        }

        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "pilo-popup"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.OnDemand

        MouseArea {
            anchors.fill: parent
            onClicked: Panels.close()
        }

        CalendarPanel {
            id: calendarPanel
            visible: Panels.isDisplayed("calendar", bar.screen)
            open: Panels.isOpen("calendar", bar.screen)
            width: calendarPanel.implicitWidth
            height: calendarPanel.implicitHeight
            x: bar.panelX(width)
            y: bar.panelY(height)
        }

        NetworkPanel {
            id: networkPanel
            visible: Panels.isDisplayed("network", bar.screen)
            open: Panels.isOpen("network", bar.screen)
            width: 340
            height: networkPanel.implicitHeight
            x: bar.panelX(width)
            y: bar.panelY(height)
        }

        SoundPanel {
            id: soundPanel
            visible: Panels.isDisplayed("sound", bar.screen)
            open: Panels.isOpen("sound", bar.screen)
            width: 380
            height: soundPanel.implicitHeight
            x: bar.panelX(width)
            y: bar.panelY(height)
        }

        WindowsMenu {
            id: windowsMenu
            visible: Panels.isDisplayed("windows", bar.screen)
            open: Panels.isOpen("windows", bar.screen)
            width: 320
            height: windowsMenu.implicitHeight
            x: bar.panelX(width)
            y: bar.panelY(height)
        }

        // Anchored launcher, opened by the bar icon.
        AppLauncher {
            id: anchoredLauncher
            visible: Panels.isDisplayed("launcher", bar.screen) && Panels.launcherAnchored
            open: Panels.isOpen("launcher", bar.screen) && Panels.launcherAnchored
            centered: false
            width: 460
            height: 520
            x: bar.panelX(width)
            y: bar.panelY(height)
        }
    }

    // ── launcher overlay ────────────────────────────────────
    PanelWindow {
        id: launcherWindow
        screen: bar.screen
        visible: Panels.isDisplayed("launcher", bar.screen) && !Panels.launcherAnchored
        color: "transparent"
        exclusiveZone: -1
        focusable: true

        anchors {
            top: true
            bottom: true
            left: true
            right: true
        }

        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "pilo-launcher"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.Exclusive

        MouseArea {
            anchors.fill: parent
            onClicked: Panels.close()
        }

        // Centered launcher, opened by Super / IPC.
        AppLauncher {
            id: launcher
            visible: Panels.isDisplayed("launcher", bar.screen) && !Panels.launcherAnchored
            open: Panels.isOpen("launcher", bar.screen) && !Panels.launcherAnchored
            centered: true
            anchors.centerIn: parent
            width: Math.min(680, parent.width - 40)
            height: Math.min(560, parent.height - 40)
        }
    }

    // ── identify overlay ────────────────────────────────────
    // Shown while the settings app's Displays category identifies monitors.
    PanelWindow {
        id: identifyOverlay
        screen: bar.screen
        visible: Displays.identifyActive
        color: "transparent"
        exclusiveZone: -1
        focusable: true

        anchors {
            top: true
            bottom: true
            left: true
            right: true
        }

        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "pilo-identify"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

        MouseArea {
            anchors.fill: parent
            onClicked: Displays.stopIdentify()
        }

        Rectangle {
            id: identifyCard
            anchors.centerIn: parent
            width: 260
            height: 180
            radius: 20
            color: Theme.withAlpha(Theme.bg, 0.94)
            border.width: 2
            border.color: Theme.teal
            scale: Displays.identifyActive ? 1.0 : 0.85
            opacity: Displays.identifyActive ? 1.0 : 0.0

            Behavior on scale {
                NumberAnimation {
                    duration: Theme.durMed
                    easing.type: Easing.OutBack
                    easing.overshoot: 1.15
                }
            }
            Behavior on opacity {
                NumberAnimation {
                    duration: Theme.durFast
                    easing.type: Easing.OutCubic
                }
            }

            ColumnLayout {
                anchors.centerIn: parent
                spacing: 4

                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: bar.identifyId > 0 ? String(bar.identifyId) : "?"
                    font.family: Theme.monoFontFamily
                    font.pixelSize: 72
                    font.weight: Font.Bold
                    color: Theme.teal
                }

                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: bar.identifyName
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSize + 2
                    font.weight: Font.DemiBold
                    color: Theme.fg
                }

                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: bar.identifyResolution
                    font.family: Theme.monoFontFamily
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.subtext
                }
            }
        }
    }

    // ── widget components ───────────────────────────────────
    Component {
        id: compLauncher
        LauncherButton { screen: bar.screen }
    }

    Component {
        id: compTaskbar
        Taskbar { screen: bar.screen }
    }

    Component {
        id: compWorkspaces
        Workspaces { screen: bar.screen }
    }

    Component {
        id: compClock
        Clock { screen: bar.screen }
    }

    Component {
        id: compNetwork
        NetworkButton { screen: bar.screen }
    }

    Component {
        id: compSound
        SoundButton { screen: bar.screen }
    }

    Component {
        id: compSettings
        SettingsButton { screen: bar.screen }
    }

    Component {
        id: compSpacer
        BarSpacer {}
    }
}

