import QtQuick 2.6
import Sailfish.Silica 1.0
import Nemo.DBus 2.0
import ShoppingList 1.0

import "pages"

ApplicationWindow {
    id: window

    property Item homePageInstance: null

    allowedOrientations: defaultAllowedOrientations
    initialPage: Component {
        HomePage {
            id: homePage
            shoppingLists: shoppingListsModel

            Component.onCompleted: window.homePageInstance = homePage
        }
    }

    cover: Component {
        CoverPage {
            shoppingLists: shoppingListsModel
        }
    }

    ApplicationStateModel {
        registry: ActorRegistry
        active: Qt.application.state === Qt.ApplicationActive
    }

    ShoppingListsModel {
        id: shoppingListsModel
        registry: ActorRegistry
        onOpen: window.openShoppingList(shopping_list_id)
        onReadyChanged: window.importLaunchLink()
        onTriggerFirstTimeRename: window.triggerFirstTimeRename(shopping_list_id)
    }

    // This is a bit funky. If the app is launched with a share url, we store
    // the url in the Qt UI to then invoke the same `importLink` method that the
    // dbus interface uses.
    property string launchLink: ""

    function importLaunchLink() {
        if (!shoppingListsModel.ready || launchLink.length === 0)
            return
        var link = launchLink
        launchLink = ""
        shoppingListsModel.importLink(link)
    }

    function openShoppingList(shoppingListId) {
        pageStack.push(Qt.resolvedUrl("pages/ShoppingListPage.qml"), {
            "shoppingListId": shoppingListId,
            "homePage": window.homePageInstance
        })
    }

    function triggerFirstTimeRename(shoppingListId) {
        var dialog = pageStack.push(Qt.resolvedUrl("pages/NameDialog.qml"), {
            "titleText": Tr.tr("Set list name"),
            "initialText": "",
            "label": "Name"
        })
        dialog.acceptDestinationAction = PageStackAction.Replace
        dialog.acceptDestinationProperties = {
            "shoppingListId": shoppingListId,
            "homePage": window.homePageInstance,
        }
        // IMPORTANT: We need to set the destination after setting the
        // properties, as the page is created as soon as acceptDestination is
        // set. If the properties are set after, the page will start with an
        // empty shoppingListId.
        dialog.acceptDestination = Qt.resolvedUrl("pages/ShoppingListPage.qml")
        dialog.nameAccepted.connect(function(name) {
            shoppingListsModel.nameShoppingList(shoppingListId, name)
        })
        dialog.onRejected.connect(function() {
            shoppingListsModel.removeShoppingList(shoppingListId)
        })
    }

    DBusAdaptor {
        service: DBusName
        path: DBusPath
        iface: DBusName.replace(/-/g, "_")
        bus: DBus.SessionBus

        function openUrl(urls) {
            console.log("openUrl called with", urls)
            window.activate()
            if (urls && urls.length > 0 && urls[0].length > 0) {
                window.launchLink = urls[0]
                window.importLaunchLink()
            }
        }
    }
}
