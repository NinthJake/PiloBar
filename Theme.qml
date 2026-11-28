pragma Singleton

import Quickshell
import QtQuick

Singleton {
    id: root

    // palette — resolved from the active scheme (Themes.qml), persisted in
    // Settings.theme. The token names are stable so every widget is unchanged.
    readonly property var scheme: Themes.find(Settings.theme)
    readonly property color bg: scheme.bg
    readonly property color fg: scheme.fg
    readonly property color line: scheme.line
    readonly property color muted: scheme.muted
    readonly property color teal: scheme.teal
    readonly property color steel: scheme.steel
    readonly property color error: scheme.error
    readonly property color warning: scheme.warning
    readonly property color plus: scheme.plus
    readonly property color subtext: Qt.rgba(
        fg.r * 0.56 + muted.r * 0.44,
        fg.g * 0.56 + muted.g * 0.44,
        fg.b * 0.56 + muted.b * 0.44,
        1
    )

    readonly property string fontFamily: "Adwaita Sans"
    readonly property string monoFontFamily: "FiraCode Nerd Font"
    readonly property string iconFontFamily: "FiraCode Nerd Font"
    readonly property int fontSize: 13
    readonly property int fontSizeSmall: 12
    readonly property int fontSizeCaption: 11
    readonly property int iconSize: 15

    readonly property int barHeight: 32
    readonly property int outerMargin: 8
    readonly property int radius: 14
    readonly property int panelRadius: 8
    readonly property int panelWidth: 340

    readonly property int durFast: Math.round(160 * motionScale)
    readonly property int durMed: Math.round(200 * motionScale)
    readonly property int durGlide: Math.round(280 * motionScale)
    readonly property int durSlow: Math.round(340 * motionScale)
    readonly property int durChrome: Math.round(380 * motionScale)
    readonly property int durSlide: Math.round(260 * motionScale)
    readonly property int durReveal: Math.round(360 * motionScale)
    readonly property int ease: Easing.OutCubic
    readonly property int easeSpring: Easing.OutBack
    readonly property real overshoot: 1.15

    // Motion intensity, from Settings → Advanced. Every duration in the shell
    // multiplies through this, so "Off" snaps straight to the end state and
    // "Subtle" keeps the shape of the motion at 60% length.
    readonly property real motionScale: Settings.motion === "off" ? 0.0
        : (Settings.motion === "subtle" ? 0.6 : 1.0)
    readonly property bool motionOn: motionScale > 0.01

    // nerd font glyphs
    readonly property string glyphLauncher: "\uf00a"
    readonly property string glyphWifi: "\uf1eb"
    readonly property string glyphEthernet: "\uf1e6"
    readonly property string glyphBluetooth: "\uf293"
    readonly property string glyphVolume: "\uf028"
    readonly property string glyphVolumeMute: "\uf026"
    readonly property string glyphSettings: "\uf013"
    readonly property string glyphShutdown: "\uf011"
    readonly property string glyphReboot: "\uf021"
    readonly property string glyphSignout: "\uf08b"
    readonly property string glyphSuspend: "\uf186"
    readonly property string glyphSearch: "\uf002"
    readonly property string glyphClose: "\uf00d"
    readonly property string glyphLeft: "\uf053"
    readonly property string glyphRight: "\uf054"
    readonly property string glyphBolt: "\uf0e7"
    readonly property string glyphFile: "\uf15b"
    readonly property string glyphApps: "\uf009"
    readonly property string glyphMonitor: "\uf108"
    readonly property string glyphArrowLeft: "\uf060"
    readonly property string glyphArrowRight: "\uf061"
    readonly property string glyphRefresh: "\uf021"
    readonly property string glyphChevronUp: "\uf077"
    readonly property string glyphChevronDown: "\uf078"
    readonly property string glyphPlus: "\uf067"
    readonly property string glyphMinus: "\uf068"
    readonly property string glyphTrash: "\uf1f8"
    readonly property string glyphLayout: "\uf00a"
    readonly property string glyphCalendar: "\uf073"
    readonly property string glyphTheme: "\uf1fc"
    readonly property string glyphOpen: "\uf08e"
    readonly property string glyphNotifications: "\uf0f3"

    function withAlpha(c, a) {
        return Qt.rgba(c.r, c.g, c.b, a)
    }
}

