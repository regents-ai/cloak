import SwiftUI

struct SkillPilotLink: View {
    static let title = "Improve a Skill"
    static let destination = URL(string: "https://regents.sh/techtree/services/skills")!

    var body: some View {
        Link(Self.title, destination: Self.destination)
            .help("Open the Skills service in your default browser")
    }
}
