// Starting state of the speech-evidence stories, as a mutation of the fixture world: one open item Dmitri owns on
// "Backend sync", and a later ready call on the same topic where Dmitri says it shipped. It is the only item the
// speech pass can pick (the others are on the live call, or already closed). Tests only.
import { PAST_CALL } from "../../support/world-presets";
import type { World } from "../../support/scenario";

export const HOME = "itm_speech_home";
export const LATER = "call_speech_later";
export const SAID = "seg_speech_later_dmitri";
export const SAID_TEXT = "The notifications refactor shipped yesterday, so that one is done.";
const OWNER = "per_dmitri";
const DAY = 86_400_000;

export function speechCandidate(w: World): void {
  const backend = w.calls.find((c) => c.id === PAST_CALL)!;
  const later = { ...structuredClone(backend), id: LATER, title: "Backend sync, follow-up", started_at: backend.started_at + DAY };
  w.calls.push(later);

  const detail = structuredClone(w.call_details.find((d) => d.call.id === PAST_CALL)!);
  detail.call = { ...detail.call, id: LATER, title: later.title, started_at: later.started_at };
  const transcript = structuredClone(w.transcripts.find((t) => t.call_id === PAST_CALL)!);
  transcript.call_id = LATER;
  for (const sp of transcript.speakers) sp.id = `${LATER}_${sp.id}`; // speakers are keyed across calls
  for (const seg of transcript.segments) {
    const dmitri = seg.speaker.speaker_id === "spk_b_dmitri";
    seg.speaker.speaker_id = `${LATER}_${seg.speaker.speaker_id}`;
    seg.id = dmitri ? SAID : `${LATER}_${seg.id}`;
    if (dmitri) Object.assign(seg, { text: SAID_TEXT, lang: "en" });
  }
  detail.speakers = transcript.speakers;
  detail.marks = transcript.marks = []; // marks are keyed across calls in the real core
  w.call_details.push(detail);
  w.transcripts.push(transcript);

  const owner = w.people.find((p) => p.id === OWNER)!;
  const item = (id: string, from: string, call: typeof later) => ({
    ...structuredClone(w.items.find((i) => i.id === from)!),
    id,
    call: { id: call.id, started_at: call.started_at, title: call.title, call_type: call.call_type },
  });
  // The topic must have another item in the later call; it is done, so it is no candidate itself.
  w.items.push({ ...item("itm_speech_other", "itm_spec", later), status: "done", done_at: later.started_at });
  w.items.push({
    ...item(HOME, "itm_retention_q", backend),
    kind: "action_item",
    text: "Move the notifications refactor behind the new queue",
    status: "open",
    review: "accepted",
    owner,
    done_at: null,
    closed_by: null,
    handoff: null,
    linked_issue: null,
  });
}
