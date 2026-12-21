import QtQuick
import QtQuick.Layouts
import adamite

// What's under the bar. It scrolls if there's no room for it.
Flickable {
    id: page
    property string name
    readonly property var ui: Look.ui
    contentWidth: width
    contentHeight: column.height
    boundsBehavior: Flickable.StopAtBounds
    interactive: contentHeight > height
    clip: true

    function show(item) {
        const y = item.mapToItem(column, 0, 0).y
        if (y < contentY)
            contentY = Math.max(0, y - 12)
        else if (y + item.height > contentY + height)
            contentY = Math.max(0, Math.min(contentHeight - height, y + item.height + 12 - height))
    }

    component Card: Rectangle {
        default property alias content: inside.data
        property alias spacing: inside.spacing
        Layout.fillWidth: true
        implicitHeight: inside.implicitHeight + 28
        radius: 14
        color: Look.card
        ColumnLayout {
            id: inside
            anchors { left: parent.left; right: parent.right; top: parent.top; margins: 14; leftMargin: 16; rightMargin: 16 }
            spacing: 8
        }
    }
    component Warning: Rectangle {
        property alias text: words.text
        Layout.fillWidth: true
        visible: words.text !== ""
        implicitHeight: words.implicitHeight + 20
        radius: 12
        color: "#4a3a12"
        Label {
            id: words
            anchors { fill: parent; margins: 10; leftMargin: 14; rightMargin: 14 }
            color: "#ffe9b0"
        }
    }
    component Bar: Item {
        id: bar
        readonly property var pieces: Look.ui && JSON.parse(App.bar(width))
        Layout.fillWidth: true
        implicitHeight: 44
        clip: true
        Repeater {
            model: bar.pieces
            Rectangle {
                required property var modelData
                x: modelData.start + 1
                width: Math.max(0, modelData.size - 2)
                height: 44
                color: modelData.color
                border { width: modelData.chosen ? 3 : 0; color: "white" }
            }
        }
    }
    component Named: ColumnLayout {
        property alias name: field.name
        property alias shown: field.shown
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        spacing: 2
        Label { text: field.about.label; Accessible.ignored: true }
        Field { id: field }
    }
    component ExportControls: ColumnLayout {
        id: saving
        readonly property var exportInfo: page.ui.export
        readonly property bool asking: !!exportInfo?.prompt
        Layout.fillWidth: true
        visible: asking || (exportInfo?.shown ?? false)
        spacing: 8
        Button {
            Layout.alignment: Qt.AlignHCenter
            visible: !saving.asking
            name: "SaveExport"
            label: saving.exportInfo?.label ?? ""
        }
        Warning { text: saving.exportInfo?.prompt ?? "" }
        Label { text: saving.exportInfo?.note ?? "" }
        RowLayout {
            Layout.alignment: Qt.AlignHCenter
            visible: saving.asking
            spacing: 12
            Button { name: "CancelExport"; label: "Cancel" }
            Button { name: "ConfirmExport"; label: "Save to USB"; look: "main" }
        }
    }

    ColumnLayout {
        id: column
        width: Math.min(900, parent.width) - 36
        height: Math.max(implicitHeight, page.height - 20)
        x: (parent.width - width) / 2
        y: 6
        spacing: 12
        Label { text: page.ui.about }
        Loader {
            Layout.fillWidth: true
            Layout.fillHeight: true
            sourceComponent: ({
                Welcome: welcome, Network: network, Keyboard: layouts, TimeZone: zones, Disk: disks,
                Space: space, Partitions: parts, Size: size, User: user, Confirm: confirm,
                Installing: installing, Done: done, Failed: failed
            })[page.name]
        }
    }

    Component {
        id: welcome
        ColumnLayout {
            spacing: 18
            Image {
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: 6
                Layout.bottomMargin: 6
                Layout.preferredWidth: 280
                Layout.preferredHeight: 78
                source: "qrc:/data/wordmark.png"
                fillMode: Image.PreserveAspectFit
                smooth: true
                mipmap: true
                Accessible.role: Accessible.Graphic
                Accessible.name: "Adamite"
            }
            Label { text: Look.fixed.intro }
            Repeater {
                model: page.ui.problems ?? []
                Warning { required property string modelData; text: modelData }
            }
            Card {
                spacing: 0
                Repeater {
                    model: Look.fixed.controls
                    ColumnLayout {
                        id: control
                        required property int index
                        required property var modelData
                        readonly property bool there: page.ui.there?.[index] ?? false
                        spacing: 12
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.topMargin: 12
                            visible: control.index > 0
                            implicitHeight: 1
                            color: Look.line
                        }
                        RowLayout {
                            spacing: 14
                            Rectangle {
                                implicitWidth: 28
                                implicitHeight: 28
                                radius: 14
                                color: control.there ? Look.accent : "transparent"
                                border { width: control.there ? 0 : 2; color: Look.button }
                                Icon {
                                    anchors.centerIn: parent
                                    visible: control.there
                                    name: "check"
                                    size: 18
                                    color: Look.background
                                }
                            }
                            // What isn't there is faint. Reading that takes more than color.
                            ColumnLayout {
                                spacing: 2
                                opacity: control.there ? 1 : 0.6
                                Label { text: control.modelData[0]; font.bold: true }
                                Label { text: control.modelData[1]; color: Look.dim }
                            }
                            Label {
                                Layout.fillWidth: false
                                visible: !control.there
                                text: "Not connected"
                                color: Look.dim
                            }
                        }
                    }
                }
            }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: network
        ColumnLayout {
            id: net
            readonly property var about: page.ui.net ?? {icon: "off", title: "", about: "", join: "", secured: null}
            spacing: 12
            Card {
                RowLayout {
                    spacing: 14
                    Rectangle {
                        implicitWidth: 48
                        implicitHeight: 48
                        radius: 24
                        color: net.about.icon === "on" ? "#2e40e0d0" : Look.button
                        Icon {
                            id: globe
                            anchors.centerIn: parent
                            name: ({on: "online", off: "online", joining: "restart", warning: "warning"})[net.about.icon]
                            size: 28
                            color: net.about.icon === "on" ? Look.accent : net.about.icon === "off" ? Look.dim : Look.text
                            RotationAnimation on rotation {
                                running: net.about.icon === "joining"
                                onStopped: globe.rotation = 0
                                from: 0
                                to: 360
                                duration: 1000
                                loops: Animation.Infinite
                            }
                        }
                    }
                    ColumnLayout {
                        spacing: 2
                        Label { text: net.about.title; font.bold: true }
                        Label { text: net.about.about; color: Look.dim }
                    }
                }
            }
            Label { text: "Wi-Fi networks"; color: Look.dim; font.bold: true }
            Label { visible: !page.ui.lists.Wifi?.count; text: Look.fixed.noWifi; color: Look.dim }
            List { name: "Wifi" }
            Card {
                visible: net.about.join !== ""
                Label { text: net.about.join; font.bold: true }
                RowLayout {
                    spacing: 12
                    Field { visible: net.about.secured === true; name: "Wifi"; placeholder: "Password" }
                    Button { name: "Connect"; label: "Connect"; look: "main" }
                }
            }
        }
    }

    Component {
        id: layouts
        RowLayout {
            spacing: 18
            List { name: "Layout"; Layout.preferredWidth: 1 }
            List { name: "Variant"; Layout.preferredWidth: 1 }
        }
    }

    Component {
        id: zones
        RowLayout {
            spacing: 18
            List { name: "Region"; Layout.preferredWidth: 1 }
            List { name: "City"; Layout.preferredWidth: 1 }
        }
    }

    Component {
        id: disks
        ColumnLayout {
            spacing: 12
            Label { visible: page.ui.noDisks ?? false; text: Look.fixed.noDisk }
            List { name: "Disk" }
        }
    }

    Component {
        id: space
        ColumnLayout {
            spacing: 12
            Label { text: page.ui.note ?? ""; color: Look.dim }
            Label { visible: locked.visible; text: "Encrypted partitions"; color: Look.dim; font.bold: true }
            List { id: locked; name: "Locked"; whole: true }
            Card {
                visible: locked.visible && locked.about.chosen >= 0
                Label { text: page.ui.unlock ?? ""; font.bold: true }
                RowLayout {
                    spacing: 12
                    Field { name: "Unlock"; placeholder: "Passphrase" }
                    Button { name: "Unlock"; label: "Unlock"; look: "main" }
                }
            }
            List { name: "Space" }
        }
    }

    Component {
        id: parts
        ColumnLayout {
            id: editor
            readonly property var card: page.ui.card ?? null
            spacing: 12
            Bar {}
            List { name: "Parts" }
            Label { text: page.ui.note ?? ""; color: Look.dim }
            Repeater {
                model: editor.card ? [] : Look.fixed.acts
                RowLayout {
                    required property var modelData
                    spacing: 8
                    Repeater {
                        model: parent.modelData
                        Button {
                            required property var modelData
                            readonly property bool home: name === "Act(Home)"
                            Layout.fillWidth: true
                            Layout.preferredWidth: 1
                            name: modelData.id
                            label: modelData.label
                            look: home && Accessible.checked ? "main" : ""
                            Accessible.role: home ? Accessible.CheckBox : Accessible.Button
                            Accessible.checkable: home
                            Accessible.checked: home && (page.ui.partHome ?? false)
                            Accessible.onToggleAction: if (home) App.press(name)
                        }
                    }
                }
            }
            Loader {
                Layout.fillWidth: true
                active: !!editor.card
                visible: active
                sourceComponent: Card {
                    spacing: 12
                    Label { text: editor.card?.title ?? ""; font.bold: true }
                    RowLayout {
                        visible: editor.card?.new ?? false
                        spacing: 8
                        Repeater {
                            model: Look.fixed.kinds
                            Button {
                                required property int index
                                required property string modelData
                                Layout.fillWidth: true
                                Layout.preferredWidth: 1
                                name: "Kind(" + index + ")"
                                label: modelData
                                look: editor.card?.kind === index ? "main" : ""
                                Accessible.role: Accessible.RadioButton
                                Accessible.checked: editor.card?.kind === index
                            }
                        }
                    }
                    RowLayout {
                        spacing: 26
                        Slider { Layout.leftMargin: 14; handle: editor.card?.handle ?? 0; words: editor.card?.size ?? "" }
                        Label { Layout.fillWidth: false; text: editor.card?.size ?? "" }
                    }
                    RowLayout {
                        Layout.alignment: Qt.AlignRight
                        spacing: 8
                        Button { name: "CardCancel"; label: "Cancel" }
                        Button { name: "CardOk"; label: "OK"; look: "main" }
                    }
                }
            }
        }
    }

    Component {
        id: size
        ColumnLayout {
            spacing: 12
            Bar {}
            RowLayout {
                spacing: 18
                Label { text: page.ui.left ?? ""; font { pixelSize: 20; bold: true } }
                Label { text: page.ui.right ?? ""; font { pixelSize: 20; bold: true } horizontalAlignment: Text.AlignRight }
            }
            Slider { room: true; handle: page.ui.handle ?? 0; fillsRight: page.ui.fillsRight ?? false; words: page.ui.left + ", " + page.ui.right }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: user
        ColumnLayout {
            spacing: 12
            Warning { text: page.ui.message ?? "" }
            RowLayout {
                spacing: 18
                Named { name: "FullName" }
                Named { name: "Name" }
            }
            RowLayout {
                spacing: 18
                Named { name: "Password"; shown: page.ui.showPassword ?? false }
                Named { name: "Repeated"; shown: page.ui.showPassword ?? false }
            }
            RowLayout {
                spacing: 18
                Named { name: "Hostname" }
                Check {
                    Layout.preferredWidth: 1
                    Layout.alignment: Qt.AlignBottom
                    name: "ShowPassword"
                    label: "Show the password"
                    on: page.ui.showPassword ?? false
                }
            }
            Check { name: "OwnIds"; label: "Choose the user and group ID"; on: page.ui.ownIds ?? false }
            RowLayout {
                visible: page.ui.ownIds ?? false
                spacing: 18
                Named { name: "Uid" }
                Named { name: "Gid" }
            }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: confirm
        ColumnLayout {
            spacing: 12
            Repeater {
                model: page.ui.warnings ?? []
                Warning { required property string modelData; text: modelData }
            }
            ColumnLayout {
                spacing: 8
                Repeater {
                    model: page.ui.summary ?? []
                    RowLayout {
                        required property var modelData
                        spacing: 8
                        Label {
                            Layout.alignment: Qt.AlignTop
                            Layout.fillWidth: false
                            Layout.preferredWidth: 170
                            text: parent.modelData[0]
                            color: Look.dim
                        }
                        Label { text: parent.modelData[1] }
                    }
                }
            }
            Check { visible: page.ui.canOffline ?? false; name: "Offline"; label: Look.fixed.offline; on: page.ui.offline ?? false }
            Check { visible: page.ui.canRemember ?? false; name: "RememberWifi"; label: Look.fixed.rememberWifi; on: page.ui.remember ?? false }
            Check { visible: page.ui.canEncrypt ?? false; name: "Encrypt"; label: Look.fixed.encrypt; on: page.ui.encrypt ?? false }
            Rectangle {
                id: start
                readonly property bool here: page.ui.focus === "Start"
                readonly property bool holding: page.ui.holding ?? false
                Layout.fillWidth: true
                implicitHeight: Math.max(64, words.implicitHeight + 24)
                radius: 16
                color: Look.danger
                focus: here
                onHereChanged: if (here) forceActiveFocus()
                Accessible.role: Accessible.Button
                Accessible.name: words.text
                Accessible.description: "Hold for 2 seconds"
                // Fills the button while it's held.
                Item {
                    id: fill
                    height: parent.height
                    clip: true
                    visible: start.holding
                    Rectangle { width: start.width; height: start.height; radius: 16; color: "#59ff938c" }
                    NumberAnimation on width { running: start.holding; from: 0; to: start.width; duration: 2000 }
                }
                Label {
                    id: words
                    anchors { left: parent.left; right: parent.right; margins: 48; verticalCenter: parent.verticalCenter }
                    text: page.ui.start ?? ""
                    color: "white"
                    font { pixelSize: 20; bold: true }
                    horizontalAlignment: Text.AlignHCenter
                    Accessible.ignored: true
                }
                Rectangle {
                    anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter }
                    visible: page.ui.pad && page.ui.ring && start.here
                    width: 24
                    height: 24
                    radius: 12
                    color: "transparent"
                    border { width: 2; color: "white" }
                    Text { anchors.centerIn: parent; text: "A"; color: "white"; font { pixelSize: 13; bold: true } }
                }
                Rectangle {
                    anchors.fill: parent
                    visible: start.here && page.ui.ring
                    radius: 16
                    color: "transparent"
                    border { width: 3; color: "white" }
                }
                MouseArea {
                    anchors.fill: parent
                    preventStealing: true
                    onPressed: App.hold(true)
                    onReleased: App.hold(false)
                    onCanceled: App.hold(false)
                    onContainsMouseChanged: if (!containsMouse) App.hold(false)
                }
            }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: installing
        ColumnLayout {
            id: installingPage
            readonly property var download: page.ui.download ?? null
            spacing: 24
            Item { Layout.fillHeight: true }
            Label { text: page.ui.doing ?? ""; font { pixelSize: 18; bold: true } }
            Rectangle {
                id: track
                Layout.fillWidth: true
                implicitHeight: 8
                radius: 4
                color: Look.button
                clip: true
                Accessible.role: Accessible.ProgressBar
                Accessible.name: installingPage.download?.text ?? page.ui.doing ?? ""
                Rectangle {
                    visible: !!installingPage.download
                    width: parent.width * (installingPage.download?.at ?? 0)
                    height: 8
                    radius: 4
                    color: Look.accent
                }
                Rectangle {
                    visible: !installingPage.download
                    width: parent.width * 0.3
                    height: 8
                    radius: 4
                    color: Look.accent
                    NumberAnimation on x {
                        running: !installingPage.download
                        from: -0.3 * track.width
                        to: track.width
                        duration: 2000
                        loops: Animation.Infinite
                    }
                }
            }
            Label { text: installingPage.download?.text ?? "" }
            Label { text: Look.fixed.wait }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: done
        ColumnLayout {
            spacing: 24
            Item { Layout.fillHeight: true }
            Label { text: page.ui.done ?? "" }
            Card {
                visible: !!page.ui.recovery
                Label { text: "Your recovery key"; font.bold: true }
                Label { text: page.ui.recovery ?? ""; font { family: "monospace"; pixelSize: 20; bold: true } }
                Label { text: Look.fixed.keepKey }
            }
            ExportControls {}
            Check {
                visible: !!page.ui.recovery
                enabled: page.ui.usable.includes(name)
                opacity: enabled ? 1 : 0.4
                name: "KeySaved"
                label: Look.fixed.keySaved
                on: page.ui.keySaved ?? false
            }
            Button {
                Layout.alignment: Qt.AlignHCenter
                implicitWidth: 260
                implicitHeight: 64
                textSize: 20
                name: "Restart"
                label: "Restart"
                look: "main"
            }
            Item { Layout.fillHeight: true }
        }
    }

    Component {
        id: failed
        ColumnLayout {
            spacing: 12
            Warning { text: page.ui.failure ?? "" }
            ExportControls {}
            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                spacing: 12
                Button { name: "Again"; label: "Try again"; look: "main" }
                Button { name: "Change"; label: "Change something" }
                Button { name: "TurnOff"; label: "Turn off" }
            }
            Flickable {
                id: logs
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.minimumHeight: 160
                contentHeight: log.height
                // Why it failed is at the end.
                onContentHeightChanged: contentY = Math.max(0, contentHeight - height)
                clip: true
                Label { id: log; width: logs.width; text: page.ui.log ?? ""; font { family: "monospace"; pixelSize: 13 } }
            }
        }
    }
}
