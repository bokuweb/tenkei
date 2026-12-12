module editor {
  type Edit = { clock: int, author: int, title: str }
  var replicas: int -> Edit
  var edits: int -> Edit
  var command: { kind: str, client: int, id: int, title: str }
  var observation: { left: str, right: str }

  pure val empty: Edit = { clock: 0, author: 0, title: "" }
  pure def view(doc: int -> Edit): { left: str, right: str } =
    { left: doc.get(1).title, right: doc.get(2).title }

  action init = all {
    replicas' = Map(1 -> empty, 2 -> empty),
    edits' = Map(),
    command' = { kind: "open", client: 0, id: 0, title: "" },
    observation' = { left: "", right: "" },
  }

  action write(client: int, id: int, title: str): bool = {
    val edit = { author: client, clock: replicas.get(client).clock + 1, title: title }
    val updated = replicas.set(client, edit)
    all {
      edits' = edits.put(id, edit),
      replicas' = updated,
      command' = { kind: "write", client: client, id: id, title: title },
      observation' = view(updated),
    }
  }

  action deliver(client: int, id: int): bool = {
    val local = replicas.get(client)
    val incoming = edits.get(id)
    val wins = (incoming.clock > local.clock) or
      (incoming.clock == local.clock and incoming.author > local.author)
    val updated = if (wins) replicas.set(client, incoming) else replicas
    all {
      edits' = edits,
      replicas' = updated,
      command' = { kind: "deliver", client: client, id: id, title: "" },
      observation' = view(updated),
    }
  }

  run mergeTest = init
    .then(write(1, 1, "Alpha"))
    .then(write(2, 2, "Beta"))
    .then(deliver(1, 2))
    .then(deliver(2, 1))
    .expect(observation == { left: "Beta", right: "Beta" })
    .then(write(1, 3, "Final"))
    .then(deliver(2, 3))
    .then(deliver(1, 2))
    .then(deliver(2, 3))
    .expect(observation == { left: "Final", right: "Final" })
}
