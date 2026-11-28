import QtQuick
import QtQuick.Shapes
import qs

// Filled background for the bar chrome. Draws one of three silhouettes:
//
//   rounded  — a plain block with per-corner radii (flush and centered bars)
//   s-curve  — a concave "cove" where the block meets the docked screen edge
//   bevel    — a straight flare that blends tangentially into a rounded corner
//
// Every silhouette is sampled into a polygon with a fixed vertex count, so
// changing `shape` (or a corner radius) morphs the outline instead of snapping
// between two different paths. Outlines live in "body space": the body occupies
// x in [0, width] and any flare reaches out to x = -overhang .. width + overhang.
//
// `shapeLeftDocked`/`shapeRightDocked` square off the left/right docked corner
// where the block is attached to a side screen edge (no flare there).
Item {
    id: root

    property string shape: "s-curve"
    property bool onTop: true
    property color color: Theme.bg
    property real radius: 0

    property real topLeftRadius: 0
    property real topRightRadius: 0
    property real bottomLeftRadius: 0
    property real bottomRightRadius: 0

    // Whether the left/right corner on the docked edge gets the shape. When
    // false it is a square corner (the bar is attached to a side screen edge).
    property bool shapeLeftDocked: true
    property bool shapeRightDocked: true

    // Flare depth multiplier. 1 draws the configured shape; smaller values pull
    // the cove/bevel back toward a plain block (the auto-hide flourish). Values
    // above 1 bloom the flare past its resting size.
    property real flare: 1

    // Vertices per outline segment. Every silhouette is sampled with these
    // counts, so two outlines always lerp vertex for vertex.
    readonly property int _segProfile: 12
    readonly property int _segFillet: 8

    readonly property real _h: Math.max(0, height)
    readonly property real _tl: Math.max(0, Math.min(topLeftRadius, _h / 2))
    readonly property real _tr: Math.max(0, Math.min(topRightRadius, _h / 2))
    readonly property real _bl: Math.max(0, Math.min(bottomLeftRadius, _h / 2))
    readonly property real _br: Math.max(0, Math.min(bottomRightRadius, _h / 2))

    // Widest flare a silhouette can reach (Bevel spans a full bar height), so
    // the drawing item is always big enough to hold any outline mid-morph.
    readonly property real _reach: Math.max(_h, 0)

    // Morph state: `_to` is the outline for the current shape and geometry,
    // `_display` is what is drawn, and `_from` is frozen at the moment `shape`
    // changes so the two can be interpolated.
    property var _to: []
    property var _from: []
    property var _display: []
    property real _morph: 1

    // ── geometry ────────────────────────────────────────────

    function _line(x0, y0, x1, y1, n) {
        let out = []
        for (let i = 1; i <= n; i++) {
            const t = i / n
            out.push({ x: x0 + (x1 - x0) * t, y: y0 + (y1 - y0) * t })
        }
        return out
    }

    // SVG-style arc (endpoint parameterisation, large-arc = 0). Returns `n`
    // points excluding the start point and including the end point.
    function _arc(x1, y1, x2, y2, r, sweep, n) {
        const dx = (x1 - x2) / 2
        const dy = (y1 - y2) / 2
        const d2 = dx * dx + dy * dy
        if (r <= 0.01 || d2 < 1e-8)
            return _line(x1, y1, x2, y2, n)

        let rr = r * r
        if (d2 > rr) {
            rr = d2
            r = Math.sqrt(d2)
        }
        const f = (sweep ? 1 : -1) * Math.sqrt(Math.max(0, (rr - d2) / d2))
        const cx = (x1 + x2) / 2 + f * dy
        const cy = (y1 + y2) / 2 - f * dx
        const a1 = Math.atan2(y1 - cy, x1 - cx)
        const a2 = Math.atan2(y2 - cy, x2 - cx)
        let d = a2 - a1
        if (sweep && d < 0)
            d += 2 * Math.PI
        else if (!sweep && d > 0)
            d -= 2 * Math.PI

        let out = []
        for (let i = 1; i <= n; i++) {
            const a = a1 + d * i / n
            out.push({ x: cx + r * Math.cos(a), y: cy + r * Math.sin(a) })
        }
        return out
    }

    function _lerp(a, b, t) {
        let out = []
        for (let i = 0; i < a.length; i++)
            out.push({ x: a[i].x + (b[i].x - a[i].x) * t,
                       y: a[i].y + (b[i].y - a[i].y) * t })
        return out
    }

    // Build the closed outline for `name` in body space, then shift it into the
    // drawing item's space (which is `_reach` wider on each side).
    function _outline(name) {
        const W = Math.max(0, width)
        const H = root._h
        if (W <= 0 || H <= 0 || _reach <= 0)
            return []

        const dockL = root.shapeLeftDocked
        const dockR = root.shapeRightDocked
        const flare = Math.max(0, Math.min(1.2, root.flare))
        const cove = Math.min(root.radius, H / 2) * flare
        const o = name === "bevel" ? H * flare : (name === "s-curve" ? cove : 0)

        // Free-edge (non-docked) corner radii. The bevel blends its flare into a
        // larger fillet so the two meet tangentially; the fillet tightens with
        // the flare so a retracted bevel reads as a plain block.
        let fl = root.onTop ? root._bl : root._tl
        let fr = root.onTop ? root._br : root._tr
        if (name === "bevel") {
            fl = dockL ? Math.min(fl * 2.4142136, H) * flare : 0
            fr = dockR ? Math.min(fr * 2.4142136, H) * flare : 0
        }
        const k = 0.2928932
        const m = 0.4142136

        let pts = []

        // ── left edge: docked corner down to the free edge ──
        pts.push({ x: (dockL && o > 0) ? -o : 0, y: 0 })
        if (name === "bevel" && dockL) {
            const fx = -fl * k
            const fy = H - fl * k
            pts = pts.concat(_line(pts[0].x, 0, fx, fy, _segProfile))
            pts = pts.concat(_arc(fx, fy, fl * m, H, fl, 0, _segFillet))
        } else if (name === "s-curve" && dockL && o > 0) {
            const nArc = Math.round(_segProfile * 0.62)
            pts = pts.concat(_arc(-o, 0, 0, cove, cove, 1, nArc))
            pts = pts.concat(_line(0, cove, 0, H - fl, _segProfile - nArc))
            pts = pts.concat(_arc(0, H - fl, fl, H, fl, 0, _segFillet))
        } else {
            pts = pts.concat(_line(0, 0, 0, H - fl, _segProfile))
            pts = pts.concat(_arc(0, H - fl, fl, H, fl, 0, _segFillet))
        }

        // ── free edge ──
        pts.push({ x: W - (name === "bevel" ? fr * m : fr), y: H })

        // ── right edge: free edge back up to the docked corner ──
        if (name === "bevel" && dockR) {
            const fx = W + fr * k
            const fy = H - fr * k
            pts = pts.concat(_arc(W - fr * m, H, fx, fy, fr, 0, _segFillet))
            pts = pts.concat(_line(fx, fy, W + o, 0, _segProfile))
        } else if (name === "s-curve" && dockR && o > 0) {
            const nLine = Math.round(_segProfile * 0.38)
            pts = pts.concat(_arc(W - fr, H, W, H - fr, fr, 0, _segFillet))
            pts = pts.concat(_line(W, H - fr, W, cove, nLine))
            pts = pts.concat(_arc(W, cove, W + o, 0, cove, 1, _segProfile - nLine))
        } else {
            pts = pts.concat(_arc(W - fr, H, W, H - fr, fr, 0, _segFillet))
            pts = pts.concat(_line(W, H - fr, W, 0, _segProfile))
        }

        // ── mirror for a bar docked at the bottom ──
        if (!root.onTop) {
            for (let i = 0; i < pts.length; i++)
                pts[i] = { x: pts[i].x, y: H - pts[i].y }
        }

        // ── shift into the drawing item's space ──
        for (let i = 0; i < pts.length; i++)
            pts[i] = { x: pts[i].x + _reach, y: pts[i].y }

        return pts
    }

    function _refresh() {
        const next = _outline(root.shape)
        root._to = next
        if (root._morph >= 1 || root._from.length !== next.length)
            root._display = next
        else
            root._display = _lerp(root._from, next, root._morph)
    }

    // ── morph ───────────────────────────────────────────────

    onShapeChanged: {
        const next = _outline(root.shape)
        const prev = root._display
        root._to = next
        // Nothing to morph from yet (first layout), or the vertex counts differ
        // (should not happen): show the new outline straight away.
        if (prev.length === 0 || prev.length !== next.length) {
            root._from = []
            root._morph = 1
            root._display = next
            return
        }
        root._from = prev.slice()
        root._morph = 0
        morphAnim.restart()
    }

    on_MorphChanged: {
        if (root._morph >= 1) {
            root._refresh()
        } else if (root._from.length > 0 && root._from.length === root._to.length) {
            root._display = _lerp(root._from, root._to, root._morph)
        }
    }

    onWidthChanged: root._refresh()
    onHeightChanged: root._refresh()
    onOnTopChanged: root._refresh()
    onRadiusChanged: root._refresh()
    onTopLeftRadiusChanged: root._refresh()
    onTopRightRadiusChanged: root._refresh()
    onBottomLeftRadiusChanged: root._refresh()
    onBottomRightRadiusChanged: root._refresh()
    onShapeLeftDockedChanged: root._refresh()
    onShapeRightDockedChanged: root._refresh()
    onFlareChanged: root._refresh()

    Component.onCompleted: root._refresh()

    // Corner radii and the cove/bevel size glide rather than snap when a
    // setting changes underneath them.
    Behavior on radius {
        NumberAnimation {
            duration: Theme.durGlide
            easing.type: Easing.OutCubic
        }
    }
    Behavior on topLeftRadius {
        NumberAnimation {
            duration: Theme.durGlide
            easing.type: Easing.OutCubic
        }
    }
    Behavior on topRightRadius {
        NumberAnimation {
            duration: Theme.durGlide
            easing.type: Easing.OutCubic
        }
    }
    Behavior on bottomLeftRadius {
        NumberAnimation {
            duration: Theme.durGlide
            easing.type: Easing.OutCubic
        }
    }
    Behavior on bottomRightRadius {
        NumberAnimation {
            duration: Theme.durGlide
            easing.type: Easing.OutCubic
        }
    }

    NumberAnimation {
        id: morphAnim
        target: root
        property: "_morph"
        from: 0
        to: 1
        duration: Theme.durSlow
        easing.type: Easing.InOutCubic
        onFinished: root._refresh()
    }

    // The outline as an SVG path string. Shapes parse this directly, which is
    // cheaper and more predictable than binding a point list.
    readonly property string _svg: {
        if (root._display.length === 0)
            return ""
        const f = (v) => Math.round(v * 100) / 100
        let s = "M " + f(root._display[0].x) + " " + f(root._display[0].y)
        for (let i = 1; i < root._display.length; i++)
            s += " L " + f(root._display[i].x) + " " + f(root._display[i].y)
        return s + " Z"
    }

    Shape {
        // The outline is built with `_reach` of padding on each side (so a
        // flare is never clipped), so the drawing item starts that far left of
        // the body to keep the body aligned with this item's x.
        x: -root._reach
        y: 0
        width: root.width + 2 * root._reach
        height: root.height
        preferredRendererType: Shape.CurveRenderer

        ShapePath {
            strokeWidth: -1
            fillColor: root.color
            PathSvg { path: root._svg }
        }
    }
}

