import ael
import ael.impl
import ael.ref

ael.Requirement("stable_todo_entries") {
    title = "Stable todo entries"
    statement = "Callers can refer to one todo by its ID for as long as the todo exists."
}

ael.Component("todo") {
    title = "Todo list"
    statement = "Applies todo commands and reports the resulting list after each command."
    satisfies = [ref.requirement("stable_todo_entries")]
    forbids = [ael.Forbid(ref.component("view")) {
        per = [ref.decision("rules_without_view")]
    }]
}

ael.Component("view") {
    title = "Todo view"
    statement = "Formats the todo list as text for display."
}

ael.Operation(ref.component("todo"), "dispatch") {
    title = "Apply one command"
    statement = "Applies one todo command and returns a status with the current list."
    errors = {duplicate = "The ID already exists and the list stays unchanged."}
    preserves = [ref.invariant("unique_todo_ids")]
}

ael.Invariant("unique_todo_ids") {
    title = "Unique todo IDs"
    statement = "Adding a todo with an existing ID returns duplicate and leaves the list unchanged."
    category = "safety"
    scope = [ref.component("todo").operation("dispatch")]
}

ael.Decision("rules_without_view") {
    title = "Keep rules apart from display"
    statement = "The todo rules never import the code that displays them."
    rationale = "Tenkei replays recorded commands against the rules without rendering anything."
    governs = [ref.component("todo"), ref.component("view")]
}

impl.Bind(ref.component("todo")) {
    owns = [impl.glob("src/todo.ts")]
}

impl.Bind(ref.component("view")) {
    owns = [impl.glob("src/view.ts")]
}

impl.Bind(ref.component("todo").operation("dispatch")) {
    code = [impl.symbol("TodoApp::dispatch", file = "src/todo.ts")]
}

impl.Bind(ref.invariant("unique_todo_ids")) {
    verified_by = [
        impl.file("test/todo.oracle.test.ts", purpose = "Runs the Tenkei law todo.unique_ids, which replays a duplicate add and compares the status and list.")
        impl.file("specs/todo-lifecycle.itf.json", purpose = "Holds the commands and expected observations that the law replays.")
        impl.file("specs/todo.qnt", purpose = "Generates the replayed history.")
    ]
    unverified = [impl.Gap {
        reason = "Covers one list and the recorded lifecycle. Other command orders and concurrent callers could still create duplicates."
    }]
}
