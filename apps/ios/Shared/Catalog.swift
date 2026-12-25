import Foundation

/// Apple Music's public catalog, which needs no account or key: names in, what the Music app plays out.
enum Catalog {
    enum Kind: String, Decodable { case song, album, artist, playlist }
    struct Found: Equatable { let name: String; let by: String?; let songs: [String]; let page: URL? }
    struct Answer: Decodable { let results: [Item] }
    struct Item: Decodable {
        let wrapperType: String?
        let trackId, collectionId: Int?
        let trackName, collectionName, artistName: String?
        let trackViewUrl, collectionViewUrl, artistViewUrl: URL?
    }

    static func find(_ what: String, _ kind: Kind) async throws -> Found {
        switch kind {
        case .song:
            guard let song = try await ask("search", ["term": what, "media": "music", "entity": "song", "limit": "1"]).first, let id = song.trackId else { break }
            return Found(name: song.trackName ?? what, by: song.artistName, songs: ["\(id)"], page: song.trackViewUrl)
        case .album:
            guard let album = try await ask("search", ["term": what, "media": "music", "entity": "album", "limit": "1"]).first, let id = album.collectionId else { break }
            return Found(name: album.collectionName ?? what, by: album.artistName, songs: songs(try await ask("lookup", ["id": "\(id)", "entity": "song", "limit": "200"])), page: album.collectionViewUrl)
        case .artist:
            let items = try await ask("search", ["term": what, "media": "music", "entity": "song", "attribute": "artistTerm", "limit": "25"])
            guard let first = items.first, let name = first.artistName else { break }
            return Found(name: name, by: nil, songs: songs(items.filter { $0.artistName == name }), page: first.artistViewUrl)
        case .playlist: break
        }
        throw failed("Apple Music has no \(kind.rawValue) called \(what)")
    }

    static func songs(_ items: [Item]) -> [String] { items.compactMap(\.trackId).map(String.init) }

    private static func ask(_ path: String, _ query: [String: String]) async throws -> [Item] {
        var url = URLComponents(string: "https://itunes.apple.com/\(path)")!
        url.queryItems = (query.merging(["country": Locale.current.region?.identifier ?? "US"]) { $1 }).map { URLQueryItem(name: $0.key, value: $0.value) }
        url.percentEncodedQuery = url.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        let (data, answer) = try await URLSession.shared.data(for: URLRequest(url: url.url!, timeoutInterval: 10))
        guard (answer as? HTTPURLResponse)?.statusCode == 200 else { throw failed("Apple Music's catalog did not answer; try again in a minute") }
        return try JSONDecoder().decode(Answer.self, from: data).results
    }
}
