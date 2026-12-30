// The mesh's people, for names and the @ picker (PROPOSALS-2026-12-I
// Part 2 §5.6). A person is `person:<id>` on the bus and on work items;
// the mesh's owner is `operator`. An organization has no owner, and each
// of its projects has its own people.

import { useEffect, useState } from "react";
import { api, type MeshPeople } from "./api";

/** `on`: the project of another mesh, such as an organization's, they are on. */
export type Person = MeshPeople["people"][number] & { on?: string };

let cache: { at: number; p: Promise<Person[]> } | null = null;

/** Everyone the answer names: the directory's people (none on a mesh with
 *  one person), then those of each project of another mesh. */
export function peopleIn(d: Pick<MeshPeople, "upgraded" | "people" | "projects">): Person[] {
  return [
    ...(d.upgraded ? d.people : []),
    ...(d.projects ?? []).flatMap((p) => [
      ...(p.operator ? [{ id: "operator", name: p.operator === "you" ? "you" : "the mesh's owner", handle: "operator", owner: true, on: p.id }] : []),
      ...p.people.map((m) => ({ ...m, handle: m.id, owner: false, on: p.id })),
    ]),
  ];
}

function everyoneSoon(): Promise<Person[]> {
  const now = Date.now();
  if (!cache || now - cache.at > 30000) {
    cache = { at: now, p: api.meshPeople().then(peopleIn).catch(() => [] as Person[]) };
  }
  return cache.p;
}

/** The directory's people, fetched at most every 30 s. Empty on a mesh with
 *  one person. */
export function peopleSoon(): Promise<Person[]> {
  return everyoneSoon().then((l) => l.filter((p) => !p.on));
}

/** Everyone who can have work here, for their names. */
export function usePeople(): Person[] {
  const [people, setPeople] = useState<Person[]>([]);
  useEffect(() => {
    let live = true;
    void everyoneSoon().then((p) => live && setPeople(p));
    return () => {
      live = false;
    };
  }, []);
  return people;
}

/** The people an item on `project` can be for: its own on a project
 *  of another mesh, else this mesh's, whose owner is `operator`. */
export function assignable(people: Person[], project: string): string[] {
  const own = people.filter((p) => p.on === project);
  return own.length ? own.map(personKey) : ["operator", ...people.filter((p) => !p.on).map(personKey)];
}

/** How a person is kept as an assignee or recipient. */
export function personKey(p: Person): string {
  return p.owner ? "operator" : `person:${p.id}`;
}

/** A `person:<id>` key as the person's name, and on `project` the owner of
 *  another mesh; anything else unchanged. The key may be as `bare` gives it. */
export function whoLabel(key: string, people: Person[], project?: string): string {
  if (key === "operator" || key === "you") return people.find((p) => p.on && p.on === project && p.owner)?.name ?? key;
  const k = key.replace(/^@/, "");
  if (!k.startsWith("person:")) return key;
  const id = k.slice("person:".length);
  return people.find((p) => p.id === id || p.handle === id)?.name ?? key;
}
