import MediaPlayer

/// Plays in the Music app, which goes on by itself afterwards.
@MainActor
enum Music {
    /// Asked for at the first song, when it is plain what for.
    private static func mayPlay() async -> Bool { await MPMediaLibrary.requestAuthorization() == .authorized }

    static func play(songs: [String]) async throws {
        guard await mayPlay() else { throw failed("Allow Waypoint to use Apple Music in Settings, then try again.") }
        try await start(MPMusicPlayerStoreQueueDescriptor(storeIDs: songs))
    }

    static func play(playlist name: String) async throws {
        guard await mayPlay() else { throw failed("Allow Waypoint to use Apple Music in Settings, then try again.") }
        let named = { ($0 as MPMediaItemCollection).value(forProperty: MPMediaPlaylistPropertyName) as? String }
        guard let found = MPMediaQuery.playlists().collections?.first(where: { named($0)?.localizedCaseInsensitiveCompare(name) == .orderedSame }), found.count > 0 else {
            throw failed("There is no playlist called “\(name)” in your library.")
        }
        try await start(MPMusicPlayerMediaItemQueueDescriptor(itemCollection: found))
    }

    private static func start(_ queue: MPMusicPlayerQueueDescriptor) async throws {
        let player = MPMusicPlayerController.systemMusicPlayer
        player.setQueue(with: queue)
        try await player.prepareToPlay()
        player.play()
    }
}
