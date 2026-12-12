module tasks {
  type Edit = { id: int, title: str }
  var saved: str
  var pending: List[Edit]
  var command: { kind: str, id: int, title: str }
  var observation: { title: str, pending: int }

  pure def view(base: str, edits: List[Edit]): { title: str, pending: int } =
    { title: if (edits.length() == 0) base else edits[edits.length() - 1].title, pending: edits.length() }

  action init = all {
    saved' = "Draft",
    pending' = List(),
    command' = { kind: "open", id: 0, title: "" },
    observation' = { title: "Draft", pending: 0 },
  }

  action rename(id: int, title: str): bool = {
    val edits = pending.append({ id: id, title: title })
    all {
      saved' = saved,
      pending' = edits,
      command' = { kind: "rename", id: id, title: title },
      observation' = view(saved, edits),
    }
  }

  action settle(id: int, ok: bool): bool = {
    val accepted = pending.select(edit => edit.id == id and ok)
    val base = if (accepted.length() == 1) accepted[0].title else saved
    val edits = pending.select(edit => edit.id != id and (accepted.length() == 0 or edit.id > id))
    all {
      saved' = base,
      pending' = edits,
      command' = { kind: if (ok) "accept" else "reject", id: id, title: "" },
      observation' = view(base, edits),
    }
  }

  run rollbackTest = init
    .then(rename(1, "Review"))
    .then(rename(2, "Publish"))
    .then(settle(1, false))
    .expect(observation == { title: "Publish", pending: 1 })
    .then(settle(2, false))
    .expect(observation == { title: "Draft", pending: 0 })
    .then(rename(3, "Review"))
    .then(rename(4, "Publish"))
    .then(settle(4, true))
    .then(settle(3, false))
    .then(rename(5, "Archive"))
    .then(settle(5, false))
    .expect(observation == { title: "Publish", pending: 0 })
}
