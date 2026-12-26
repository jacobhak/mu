import Charts
import SwiftUI
import UIKit

final class PresentedChartCell: UITableViewCell {
    static let reuse = "PresentedChartCell"

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        separatorInset = UIEdgeInsets(top: 0, left: 10000, bottom: 0, right: 0)
    }

    required init?(coder: NSCoder) { fatalError() }

    #if DEBUG
    private(set) var smokeChartKind: String?
    #endif

    func configure(_ chart: NativeChart, timing: WorkTiming?) {
        #if DEBUG
        switch chart.kind {
        case .line: smokeChartKind = "line"
        case .scatter: smokeChartKind = "scatter"
        case .time: smokeChartKind = "time"
        case .bar: smokeChartKind = "bar"
        case .spark: smokeChartKind = "spark"
        }
        #endif
        contentConfiguration = UIHostingConfiguration {
            PresentedChartView(chart: chart, timing: timing)
                .frame(maxWidth: .infinity)
        }.margins(.horizontal, TranscriptLayout.margin).margins(.vertical, 6)
    }
}

private struct PresentedChartView: View {
    let chart: NativeChart
    let timing: WorkTiming?
    private let colors: [Color] = [.blue, .orange, .teal, .purple, .red, .green, .pink, .indigo, .brown, .cyan, .mint, .yellow]

    private var kind: String {
        switch chart.kind {
        case .line: "Line"
        case .scatter: "Scatter"
        case .time: "Time"
        case .bar: "Bar"
        case .spark: "Spark"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(chart.title.isEmpty ? "\(kind) chart" : chart.title)
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("presentedChart-\(kind.lowercased())")
            switch chart.kind {
            case .line, .scatter:
                xy
                legend
            case .time:
                time
                legend
            case .bar: bars
            case .spark: spark
            }
            if let time = timing?.display(at: Date(), estimated: false) {
                Text(time.short).font(.footnote).foregroundStyle(.secondary).accessibilityLabel(time.spoken)
            }
        }
        .padding(12)
        .background(Color(uiColor: .themeSurface), in: RoundedRectangle(cornerRadius: 14))
        .themed()
    }

    private var height: CGFloat { min(280, max(125, CGFloat(chart.height) * 13)) }

    private func seriesID(_ i: Int) -> PlottableValue<Int> { .value("Series", i) }

    private var xy: some View {
        Chart {
            ForEach(chart.series.indices, id: \.self) { i in
                ForEach(chart.series[i].points.indices, id: \.self) { j in
                    let point = chart.series[i].points[j]
                    let x = PlottableValue.value("X", point.x)
                    let y = PlottableValue.value("Y", point.y)
                    if chart.kind == .scatter || chart.series[i].points.count == 1 {
                        PointMark(x: x, y: y)
                            .foregroundStyle(colors[i % colors.count])
                            .accessibilityLabel(chart.series[i].name)
                            .accessibilityValue("\(point.x.formatted()), \(point.y.formatted())")
                    } else {
                        LineMark(x: x, y: y, series: seriesID(i))
                            .foregroundStyle(colors[i % colors.count])
                            .accessibilityLabel(chart.series[i].name)
                            .accessibilityValue("\(point.x.formatted()), \(point.y.formatted())")
                    }
                }
            }
        }
        .chartXScale(domain: .automatic(includesZero: false))
        .chartYScale(domain: .automatic(includesZero: false))
        .frame(height: height)
        .accessibilityLabel("\(kind) chart")
    }

    private var time: some View {
        Chart {
            ForEach(chart.series.indices, id: \.self) { i in
                ForEach(chart.series[i].points.indices, id: \.self) { j in
                    let point = chart.series[i].points[j]
                    let date = Date(timeIntervalSince1970: point.x)
                    let x = PlottableValue.value("Date", date)
                    let y = PlottableValue.value("Y", point.y)
                    if chart.series[i].points.count == 1 {
                        PointMark(x: x, y: y)
                            .foregroundStyle(colors[i % colors.count])
                            .accessibilityLabel(chart.series[i].name)
                            .accessibilityValue("\(date.formatted()), \(point.y.formatted())")
                    } else {
                        LineMark(x: x, y: y, series: seriesID(i))
                            .foregroundStyle(colors[i % colors.count])
                            .accessibilityLabel(chart.series[i].name)
                            .accessibilityValue("\(date.formatted()), \(point.y.formatted())")
                    }
                }
            }
        }
        .chartYScale(domain: .automatic(includesZero: false))
        .frame(height: height)
        .accessibilityLabel("Time chart")
    }

    private var legend: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 12) {
                ForEach(chart.series.indices, id: \.self) { i in
                    Label(chart.series[i].name, systemImage: "circle.fill")
                        .foregroundStyle(colors[i % colors.count])
                        .font(.caption)
                        .fixedSize()
                }
            }
        }.scrollIndicators(.hidden)
    }

    private var bars: some View {
        Chart(chart.bars.indices, id: \.self) { i in
            BarMark(x: .value("Value", chart.bars[i].value), y: .value("Category", String(i)))
                .foregroundStyle(Color(uiColor: .themeBlue))
                .accessibilityLabel(chart.bars[i].label)
                .accessibilityValue(chart.bars[i].value.formatted())
        }
        .chartYAxis {
            AxisMarks(values: chart.bars.indices.map(String.init)) { axisValue in
                AxisValueLabel {
                    if let key = axisValue.as(String.self), let i = Int(key), chart.bars.indices.contains(i) {
                        Text(chart.bars[i].label).lineLimit(1).frame(maxWidth: 105, alignment: .trailing)
                    }
                }
            }
        }
        .frame(height: max(100, CGFloat(chart.bars.count) * 30 + 26))
        .accessibilityLabel("Bar chart")
    }

    private var spark: some View {
        Chart(chart.values.indices, id: \.self) { i in
            if chart.values.count == 1 {
                PointMark(x: .value("Sample", i), y: .value("Value", chart.values[i]))
            } else {
                LineMark(x: .value("Sample", i), y: .value("Value", chart.values[i]))
            }
        }
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
        .chartYScale(domain: .automatic(includesZero: false))
        .frame(height: min(height, 100))
        .accessibilityLabel("Spark chart")
    }
}
