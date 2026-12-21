// The mesh's people, for names and the @ picker (PROPOSALS-2026-12-I
// Part 2 §5.6). A person is `person:<id>` on the bus and on work items;
// the mesh's owner is `operator`.

import { useEffect, useState } from "react";
import { api, type MeshPeople } from "./api";

export type Person = MeshPeople["people"][number];

let cache: { at: number; p: Promise<Person[]> } | null = null;

/** The directory's people, fetched at most every 30 s. Empty on a mesh with
 *  one person. */
export function peopleSoon(): Promise<Person[]> {
  const now = Date.now();
  if (!cache || now - cache.at > 30000) {
    cache = { at: now, p: api.meshPeople().then((d) => (d.upgraded ? d.people : [])).catch(() => [] as Person[]) };
  }
  return cache.p;
}

export function usePeople(): Person[] {
  const [people, setPeople] = useState<Person[]>([]);
  useEffect(() => {
    let live = true;
    void peopleSoon().then((p) => live && setPeople(p));
    return () => {
      live = false;
    };
  }, []);
  return people;
}

/** How a person is kept as an assignee or recipient. */
export function personKey(p: Person): string {
  return p.owner ? "operator" : `person:${p.id}`;
}

/** A `person:<id>` key as the person's name; anything else unchanged. */
export function whoLabel(key: string, people: Person[]): string {
  if (!key.startsWith("person:")) return key;
  const id = key.slice("person:".length);
  return people.find((p) => p.id === id || p.handle === id)?.name ?? key;
}
