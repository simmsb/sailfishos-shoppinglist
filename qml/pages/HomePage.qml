import QtQuick 2.6
import Sailfish.Silica 1.0
import "../components"

Page {
    id: page

    property var shoppingLists
    allowedOrientations: defaultAllowedOrientations

    SilicaListView {
        id: view
        anchors.fill: parent
        model: shoppingLists.items

        header: PageHeader {
            title: Tr.tr("Shopping lists")
        }

        PullDownMenu {
            MenuItem {
                text: Tr.tr("About")
                onClicked: pageStack.push(Qt.resolvedUrl("AboutPage.qml"))
            }
            MenuItem {
                text: Tr.tr("Import list")
                onClicked: page.importShoppingList()
            }
            MenuItem {
                text: Tr.tr("New list")
                onClicked: page.createShoppingList()
            }
        }

        ViewPlaceholder {
            enabled: shoppingLists.items.count === 0
            text: Tr.tr("No shopping lists")
            hintText: Tr.tr("Pull down to create or import a list")
        }

        delegate: ListItem {
            id: row
            contentHeight: content.height + Theme.paddingMedium
            width: view.width

            onClicked: {
                page.openShoppingList(shoppingListId)
            }

            Column {
                id: content
                anchors {
                    left: parent.left
                    right: parent.right
                    leftMargin: Theme.horizontalPageMargin
                    rightMargin: Theme.horizontalPageMargin
                    verticalCenter: parent.verticalCenter
                }
                spacing: Theme.paddingSmall

                // TODO: use an opal delegate here
                Item {
                    width: parent.width
                    height: Math.max(nameLabel.height, timeLabel.height)

                    Label {
                        id: timeLabel
                        anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                        visible: text.length > 0
                        text: LiveTimeFormat.formatDate(new Date(updatedAt), Formatter.DurationElapsed)
                        color: row.highlighted ? Theme.secondaryHighlightColor : Theme.secondaryColor
                        font.pixelSize: Theme.fontSizeExtraSmall
                    }

                    Label {
                        id: nameLabel
                        width: timeLabel.visible
                               ? parent.width - timeLabel.width - Theme.paddingMedium
                               : parent.width
                        anchors.verticalCenter: parent.verticalCenter
                        text: shoppingListName.length > 0 ? shoppingListName : Tr.tr("<unnamed list>")
                        color: row.highlighted ? Theme.highlightColor : Theme.primaryColor
                        truncationMode: TruncationMode.Fade
                    }
                }

                Label {
                    width: parent.width
                    visible: preview.length > 0
                    text: preview
                    color: row.highlighted ? Theme.secondaryHighlightColor : Theme.secondaryColor
                    font.pixelSize: Theme.fontSizeSmall
                    truncationMode: TruncationMode.Fade
                }
            }
        }
    }

    RemorsePopup {
        id: remorse
    }

    function deleteList(shoppingListId) {
        var message = Tr.tr("List deleted")
        remorse.execute(message, function() {
            shoppingLists.removeShoppingList(shoppingListId)
        })
    }

    function openShoppingList(shoppingListId) {
        pageStack.push(Qt.resolvedUrl("ShoppingListPage.qml"), {
            "shoppingListId": shoppingListId,
            "homePage": page,
        })
    }

    function createShoppingList() {
        // I'm not sure if I like this. To have a 'nice' animation when creating
        // a new list, we create the list preemptively by calling this method on
        // the model, which will create the list, then invoke the
        // `triggerFirstTimeRename` signal in root.qml.
        //
        // `root.qml` then handles setting up the renaming dialog. Which if
        // cancelled deletes the list, and if accepted just sends a rename
        // message and immediately opens the list.
        //
        // I suppose this is okay, but I'd prefer it if the code could live
        // here, instead of in root.qml. One option I guess is to use two
        // ShoppingListModels, one for the homepage and one for the cover, but
        // that also feels a bit bad?
        shoppingLists.createShoppingList()
    }

    function importShoppingList() {
        var dialog = pageStack.push(Qt.resolvedUrl("ImportDialog.qml"))
        dialog.linkAccepted.connect(function(text) {
            shoppingLists.importLink(text)
        })
    }
}
