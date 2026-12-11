import SwiftUI

/// The install counts switch, on the first-run screen and in General settings.
struct InstallCountsToggle: View {
    @AppStorage(InstallCounts.enabledKey) private var on = true

    var body: some View {
        Toggle(isOn: $on) {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(InstallCounts.title).font(.whimbrelBody(.callout))
                Text(InstallCounts.note)
                    .font(.whimbrelBody(.caption))
                    .foregroundStyle(Color.whimbrelTextSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(.switch)
    }
}
