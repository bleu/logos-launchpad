import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 1.15

Item {
    id: root
    width: 480
    height: 320

    property bool pending: false
    property string statusMessage: "Enter a transaction hash to read an indexed trade."

    function callBackend(method, args, showReply) {
        if (pending)
            return

        pending = true
        statusMessage = "Waiting for the backend..."
        try {
            logos.callModuleAsync("launchpad_core", method, args, function(payload) {
                root.pending = false
                try {
                    var reply = JSON.parse(payload)
                    if (reply !== null && typeof reply === "object" && typeof reply.error === "string") {
                        root.statusMessage = "Read error: " + reply.error
                        if (typeof reply.message === "string")
                            root.statusMessage += " (" + reply.message + ")"
                        return
                    }
                    root.statusMessage = showReply(reply)
                } catch (error) {
                    root.statusMessage = "Reply error: " + error.message
                }
            }, 5000)
        } catch (error) {
            pending = false
            statusMessage = "Call error: " + error.message
        }
    }

    function readTrade() {
        callBackend("get_indexed_trade", [transactionHash.text.trim()], function(reply) {
            if (!reply || reply.success !== true || !reply.value)
                throw new Error("Expected an indexed trade")

            var trade = reply.value
            return "Bonding-curve trade in block " + trade.block_id + "\n"
                    + trade.amount_in + " collateral in / " + trade.amount_out + " launch tokens out\n"
                    + "Namespace: " + trade.namespace + "\n"
                    + "Pool: " + trade.pool
        })
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 24
        spacing: 16

        Label {
            Layout.fillWidth: true
            text: "Launchpad sales"
            font.pixelSize: 22
            wrapMode: Text.Wrap
        }

        TextField {
            id: transactionHash
            Layout.fillWidth: true
            placeholderText: "Transaction hash"
            Accessible.name: placeholderText
            enabled: !root.pending
            onAccepted: if (text.trim().length > 0) root.readTrade()
        }

        RowLayout {
            Button {
                text: "Read indexed trade"
                enabled: !root.pending && transactionHash.text.trim().length > 0
                onClicked: root.readTrade()
            }

            Button {
                text: "Test backend"
                enabled: !root.pending
                onClicked: root.callBackend("get_status", [], function(reply) {
                    if (reply !== "Backend OK")
                        throw new Error("Expected Backend OK")
                    return reply
                })
            }
        }

        Label {
            Layout.fillWidth: true
            text: root.statusMessage
            wrapMode: Text.Wrap
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }

        BusyIndicator {
            running: root.pending
            visible: running
        }

        Item {
            Layout.fillHeight: true
        }
    }
}
