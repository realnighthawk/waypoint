import CarPlay

/// The car's screen: the directions and calls that wait for a tap. The rest waits on the phone, since the car is for driving. The car shows it only
/// when the app is signed with Apple's CarPlay entitlement (build.sh).
final class CarScene: UIResponder, CPTemplateApplicationSceneDelegate {
    private(set) static weak var current: CarScene?
    private weak var scene: CPTemplateApplicationScene?
    private let list = CPListTemplate(title: "Waypoint", sections: [])

    func templateApplicationScene(_ scene: CPTemplateApplicationScene, didConnect interface: CPInterfaceController) {
        (self.scene, Self.current) = (scene, self)
        list.emptyViewTitleVariants = ["Nothing waiting"]
        list.emptyViewSubtitleVariants = ["Directions and calls your assistants prepare appear here."]
        Phone.shared.readWaiting()
        interface.setRootTemplate(list, animated: false, completion: nil)
    }

    func templateApplicationScene(_: CPTemplateApplicationScene, didDisconnectInterfaceController _: CPInterfaceController) { (scene, Self.current) = (nil, nil) }

    func sceneDidBecomeActive(_: UIScene) { Phone.shared.readWaiting() }

    func show(_ waiting: [Handoff]) {
        list.updateSections([CPListSection(items: waiting.filter(\.isForDriving).map { handoff in
            let row = CPListItem(text: handoff.title, detailText: handoff.detail, image: UIImage(systemName: handoff.symbol))
            row.handler = { [weak self] _, done in
                Task {
                    await Phone.shared.start(handoff.id, in: self?.scene)
                    done()
                }
            }
            return row
        })])
    }
}
