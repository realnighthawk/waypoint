import Foundation
import HealthKit

/// What Health keeps, read and never written. iOS seals it while the phone is locked, so then there is nothing to read. It never tells an app that
/// reading was refused, so the app keeps that the person was asked.
final class HealthCapability: OnDevice {
    let name = "apple-health"
    let title = "Health"
    let symbol = "heart"
    let summary = "Steps, sleep, heart and workouts, while the phone is unlocked."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"daily","title":"Health by day",
      "description":"From Apple Health, for each day: steps, distance, active energy, exercise minutes, resting heart rate, heart rate variability, and hours asleep the night that ended that day. What is missing was not measured, or is not shared. Works only while the phone is unlocked.",
      "inputSchema":{"type":"object","properties":{
        "start":{"type":"string","description":"The first day, like 2026-01-31. Today unless said"},
        "end":{"type":"string","description":"The last day. Today unless said; at most 31 days in all"}},"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":false}},
     {"name":"workouts","title":"Workouts",
      "description":"Workouts in Apple Health, newest first: what, when, minutes, energy and distance. Works only while the phone is unlocked.",
      "inputSchema":{"type":"object","properties":{
        "start":{"type":"string","description":"The first day, like 2026-01-31. A week ago unless said"},
        "end":{"type":"string","description":"The last day. Today unless said; at most 31 days in all"}},"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":false}}]
    """

    struct Day: Encodable {
        let day: String
        var steps, distanceKm, activeKcal, exerciseMinutes, restingHeartRate, heartRateVariabilityMs, hoursAsleep: Double?
    }
    struct Workout: Encodable { let activity: String; let start: Date; let minutes: Double; let activeKcal, distanceKm: Double? }
    private struct Days: Decodable { let start, end: String? }

    private static let sums: [(HKQuantityTypeIdentifier, HKUnit, WritableKeyPath<Day, Double?> & Sendable)] = [
        (.stepCount, .count(), \.steps), (.distanceWalkingRunning, .meterUnit(with: .kilo), \.distanceKm),
        (.activeEnergyBurned, .kilocalorie(), \.activeKcal), (.appleExerciseTime, .minute(), \.exerciseMinutes),
    ]
    private static let averages: [(HKQuantityTypeIdentifier, HKUnit, WritableKeyPath<Day, Double?> & Sendable)] = [
        (.restingHeartRate, .count().unitDivided(by: .minute()), \.restingHeartRate),
        (.heartRateVariabilitySDNN, .secondUnit(with: .milli), \.heartRateVariabilityMs),
    ]
    private static let sleep = HKCategoryType(.sleepAnalysis)
    private let store = HKHealthStore()

    var allowed: Bool { HKHealthStore.isHealthDataAvailable() && Station.choices.bool(forKey: "health-allowed") }

    func ask() async -> Bool {
        let read = Set((Self.sums + Self.averages).map { HKQuantityType($0.0) as HKObjectType } + [Self.sleep, .workoutType()])
        guard (try? await store.requestAuthorization(toShare: [], read: read)) != nil else { return false }
        Station.choices.set(true, forKey: "health-allowed")
        return true
    }

    func about(tool: String, arguments: String) throws -> String? { tool == "workouts" ? "your workouts" : "your health" }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        let asked = try Wire.decoder.decode(Days.self, from: input)
        let days = try Self.span(from: asked.start, to: asked.end, orBack: tool == "workouts" ? 6 : 0)
        do {
            switch tool {
            case "daily": return try await daily(days)
            case "workouts": return try await workouts(days)
            default: throw failed("no tool named \(tool)")
            }
        } catch let error as HKError where error.code == .errorDatabaseInaccessible {
            throw failed("the phone is locked, and Health can be read only while it is unlocked; ask the person to unlock it")
        }
    }

    /// Whole days, in the phone's own time.
    static func span(from: String?, to: String?, orBack back: Int, now: Date = .now, calendar: Calendar = .current) throws -> DateInterval {
        func day(_ text: String) throws -> Date {
            guard let parts = text.wholeMatch(of: /(\d{4})-(\d\d)-(\d\d)/),
                  let date = calendar.date(from: DateComponents(year: Int(parts.1), month: Int(parts.2), day: Int(parts.3))) else { throw failed("\(text) is not a day like 2026-01-31") }
            return date
        }
        let last = try to.map(day) ?? calendar.startOfDay(for: now)
        let first = try from.map(day) ?? calendar.date(byAdding: .day, value: -back, to: last)!
        guard first <= last else { throw failed("the first day is after the last") }
        guard calendar.dateComponents([.day], from: first, to: last).day! < 31 else { throw failed("at most 31 days at a time") }
        return DateInterval(start: first, end: calendar.date(byAdding: .day, value: 1, to: last)!)
    }

    private func daily(_ span: DateInterval) async throws -> [Day] {
        let calendar = Calendar.current
        var starts: [Date] = [], at = span.start
        while at < span.end { starts.append(at); at = calendar.date(byAdding: .day, value: 1, to: at)! }
        var days = starts.map { start in
            let c = calendar.dateComponents([.year, .month, .day], from: start)
            return Day(day: String(format: "%04d-%02d-%02d", c.year!, c.month!, c.day!))
        }
        for (options, kinds) in [(HKStatisticsOptions.cumulativeSum, Self.sums), (.discreteAverage, Self.averages)] {
            for (kind, unit, path) in kinds {
                let samples = HKSamplePredicate.quantitySample(type: HKQuantityType(kind), predicate: HKQuery.predicateForSamples(withStart: span.start, end: span.end))
                let query = HKStatisticsCollectionQueryDescriptor(predicate: samples, options: options, anchorDate: span.start, intervalComponents: DateComponents(day: 1))
                let read = try await query.result(for: store)
                for (i, start) in starts.enumerated() {
                    let found = read.statistics(for: start)
                    days[i][keyPath: path] = (options == .cumulativeSum ? found?.sumQuantity() : found?.averageQuantity()).map { Self.rounded($0.doubleValue(for: unit)) }
                }
            }
        }
        let night = HKQuery.predicateForSamples(withStart: calendar.date(byAdding: .day, value: -1, to: span.start), end: span.end)
        let asleep = try await HKSampleQueryDescriptor(predicates: [.categorySample(type: Self.sleep, predicate: night)], sortDescriptors: [SortDescriptor(\.startDate)]).result(for: store)
            .filter { HKCategoryValueSleepAnalysis.allAsleepValues.map(\.rawValue).contains($0.value) }.map { DateInterval(start: $0.startDate, end: $0.endDate) }
        for (i, start) in starts.enumerated() {
            // A night is from six in the evening before.
            let hours = Self.covered(asleep, in: DateInterval(start: calendar.date(byAdding: .hour, value: -6, to: start)!, end: calendar.date(byAdding: .hour, value: 18, to: start)!)) / 3600
            if hours > 0 { days[i].hoursAsleep = Self.rounded(hours) }
        }
        return days
    }

    /// The time these cover, in seconds. A watch and a phone may both have kept the same night.
    static func covered(_ spans: [DateInterval], in whole: DateInterval) -> TimeInterval {
        var total = 0.0, upTo = whole.start
        for span in spans.compactMap({ $0.intersection(with: whole) }).sorted(by: { $0.start < $1.start }) where span.end > upTo {
            total += span.end.timeIntervalSince(max(span.start, upTo))
            upTo = span.end
        }
        return total
    }

    private func workouts(_ span: DateInterval) async throws -> [Workout] {
        let query = HKSampleQueryDescriptor(predicates: [.workout(HKQuery.predicateForSamples(withStart: span.start, end: span.end))], sortDescriptors: [SortDescriptor(\.startDate, order: .reverse)], limit: 100)
        return try await query.result(for: store).map { done in
            let sum = { (kind: HKQuantityTypeIdentifier, unit: HKUnit) in done.statistics(for: HKQuantityType(kind))?.sumQuantity().map { Self.rounded($0.doubleValue(for: unit)) } }
            let km = HKUnit.meterUnit(with: .kilo)
            return Workout(activity: Self.named(done.workoutActivityType), start: done.startDate, minutes: (done.duration / 60).rounded(), activeKcal: sum(.activeEnergyBurned, .kilocalorie()),
                           distanceKm: sum(.distanceWalkingRunning, km) ?? sum(.distanceCycling, km) ?? sum(.distanceSwimming, km))
        }
    }

    private static func rounded(_ value: Double) -> Double { (value * 10).rounded() / 10 }

    private static func named(_ activity: HKWorkoutActivityType) -> String {
        switch activity {
        case .walking: "walking"
        case .running: "running"
        case .cycling: "cycling"
        case .swimming: "swimming"
        case .hiking: "hiking"
        case .yoga: "yoga"
        case .traditionalStrengthTraining, .functionalStrengthTraining: "strength training"
        case .highIntensityIntervalTraining: "interval training"
        case .elliptical: "elliptical"
        case .rowing: "rowing"
        case .tennis: "tennis"
        case .badminton: "badminton"
        case .cricket: "cricket"
        case .soccer: "football"
        case .basketball: "basketball"
        case .pilates: "pilates"
        case .coreTraining: "core training"
        case .cardioDance, .socialDance: "dance"
        default: "other"
        }
    }
}
