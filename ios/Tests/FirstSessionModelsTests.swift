import Foundation

@main
struct FirstSessionModelsTests {
    private struct Refused: Error {}

    static func main() {
        choiceWaitsForTheNextAgentOfItsHostOnly()
        openSessionTakesTheChoiceInstead()
        savedDefaultClearsOnlyItsHost()
        onlyASuccessfulStartConsumesTheChoice()
        earlierStartKeepsANewerChoice()
        changedSubmissionsNeedANewCheck()
        anAgentWithoutAModelSelectsTheReadyOneBeforeSending()
        onlyHostExpandedCommandsAreTasks()
        print("FirstSessionModelsTests passed")
    }

    private static func anAgentWithoutAModelSelectsTheReadyOneBeforeSending() {
        precondition(SetupStep(model: "", canSend: true, readyModel: "p/m") == .select("p/m"))
        precondition(SetupStep(model: "p/m", canSend: true, readyModel: "p/m") == .send)
        precondition(SetupStep(model: "", canSend: false, readyModel: "p/m") == .setUp)
        precondition(SetupStep(model: "p/m", canSend: false, readyModel: nil) == .setUp)
        precondition(SetupStep(model: "", canSend: nil, readyModel: nil) == .send)
        precondition(SetupStep.confirms("p/m", selected: "p/m"))
        precondition(SetupStep.confirms("p/m", selected: "p/m:high"))
        precondition(!SetupStep.confirms("", selected: "p/m"))
        precondition(!SetupStep.confirms("p/other", selected: "p/m"))
    }

    private static func onlyHostExpandedCommandsAreTasks() {
        func task(_ name: String, _ argument: String? = nil, mode: String = "") -> Bool {
            SetupStep.slashStartsTask(name: name, argument: argument, builtins: ["model", "new"], mode: mode)
        }
        precondition(task("plan") && task("skill:review", "this") && task("plan", "a feature", mode: "plan"))
        precondition(!task("model", "p/m") && !task("new") && !task("plan", mode: "plan"))
    }

    private static func changedSubmissionsNeedANewCheck() {
        let pending = PendingFirstTask(model: "one", draft: "hello", images: [Data([1])])
        precondition(pending.canResume(visible: true, model: "one", draft: "hello", images: [Data([1])]))
        precondition(!pending.canResume(visible: false, model: "one", draft: "hello", images: [Data([1])]))
        precondition(!pending.canResume(visible: true, model: "two", draft: "hello", images: [Data([1])]))
        precondition(!pending.canResume(visible: true, model: "one", draft: "edited", images: [Data([1])]))
        precondition(!pending.canResume(visible: true, model: "one", draft: "hello", images: [Data([2])]))
        precondition(!pending.canResume(visible: true, model: "one", draft: "hello", images: []))
    }

    private static func choiceWaitsForTheNextAgentOfItsHostOnly() {
        var models = FirstSessionModels()
        precondition(models["a"] == nil)
        models.choose("one", in: "a", openSession: nil)
        precondition(models["a"] == "one")
        precondition(models["b"] == nil)
        models.choose("two", in: "b", openSession: nil)
        precondition(models["a"] == "one" && models["b"] == "two")
    }

    private static func openSessionTakesTheChoiceInstead() {
        var models = FirstSessionModels()
        var applied: [String] = []
        models.choose("one", in: "a", openSession: { applied.append($0) })
        precondition(applied == ["one"])
        precondition(models["a"] == nil)
    }

    private static func savedDefaultClearsOnlyItsHost() {
        var models = FirstSessionModels()
        models.choose("one", in: "a", openSession: nil)
        models.choose("two", in: "b", openSession: nil)
        models.savedDefault(in: "a")
        precondition(models["a"] == nil)
        precondition(models["b"] == "two")
    }

    private static func onlyASuccessfulStartConsumesTheChoice() {
        var models = FirstSessionModels()
        models.choose("one", in: "a", openSession: nil)
        models.choose("one", in: "b", openSession: nil)
        models.started(Result<Void, Error>.failure(Refused()), model: "one", in: "a")
        precondition(models["a"] == "one")
        models.started(Result<Void, Error>.success(()), model: "one", in: "a")
        precondition(models["a"] == nil)
        precondition(models["b"] == "one")
    }

    private static func earlierStartKeepsANewerChoice() {
        var models = FirstSessionModels()
        models.choose("one", in: "a", openSession: nil)
        models.choose("two", in: "a", openSession: nil)
        models.started(Result<Void, Error>.success(()), model: "one", in: "a")
        precondition(models["a"] == "two")
    }
}
