import Foundation

enum VMFormat {
  static func memory(_ mebibytes: Int) -> String {
    Measurement(value: Double(mebibytes), unit: UnitInformationStorage.mebibytes)
      .formatted(
        .measurement(
          width: .abbreviated, usage: .asProvided,
          numberFormatStyle: .number.precision(.fractionLength(0))))
  }

  static func angle(_ degrees: Int) -> String {
    Measurement(value: Double(degrees), unit: UnitAngle.degrees)
      .formatted(
        .measurement(
          width: .narrow, usage: .asProvided,
          numberFormatStyle: .number.precision(.fractionLength(0))))
  }
}
