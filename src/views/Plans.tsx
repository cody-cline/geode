import { useCallback, useEffect, useState } from "react";
import clsx from "clsx";
import {
  ClipboardList,
  Loader2,
  Package,
  Plus,
  Trash2,
  TriangleAlert,
} from "lucide-react";

import Modal from "../components/Modal";
import { api, errorMessage } from "../lib/api";
import { relativeTime } from "../lib/format";
import { inTurn, lastPicked } from "../lib/plan";
import { actionHint } from "../lib/shortcuts";
import { useActionShortcut } from "../lib/useActionShortcut";
import { useStore } from "../lib/store";
import { term } from "../lib/glossary";
import type { Plan } from "../lib/types";

import styles from "./Plans.module.css";

export default function Plans() {
  const navigate = useStore((s) => s.navigate);
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);

  const [plans, setPlans] = useState<Plan[] | null>(null);
  /**
   * Why the list could not be read, when it could not.
   *
   * `plans` at `[]` after a failed read is what makes this screen say "Create
   * your first plan", which is a different claim from "I could not look" and
   * the wrong one. A plan is an evening's collecting and there is nothing
   * anywhere that could put it back, so being wrong here reads as "they are
   * gone" — and the only thing the empty state offers is starting again.
   */
  const [plansError, setPlansError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  /** The dialog state the other two screens have; Plans makes one outright. */
  /** The plan the delete dialog is asking about, if it is open. */
  const [asking, setAsking] = useState<Plan | null>(null);

  const load = useCallback(async () => {
    try {
      setPlans(await api.listPlans());
      setPlansError(null);
    } catch (e) {
      reportError("Could not load plans", e);
      // Still [] rather than null, so the skeletons stop; the branch for this
      // is checked before the one for having no plans.
      setPlans([]);
      setPlansError(errorMessage(e));
    }
  }, [reportError]);

  useEffect(() => {
    void load();
  }, [load]);

  async function create() {
    setCreating(true);
    try {
      const plan = await api.createPlan(`Plan ${(plans?.length ?? 0) + 1}`);
      navigate({ view: "plan", id: plan.id });
    } catch (e) {
      reportError("Could not create a plan", e);
    } finally {
      setCreating(false);
    }
  }


  // Plans has no dialog to open: the button makes one and navigates into it,
  // so the key does exactly what the button does rather than a lighter version.
  useActionShortcut("newThing", (e) => {
    e.preventDefault();
    if (!creating) void create();
  });

  async function remove(plan: Plan) {
    // The question has been answered, so the dialog goes before the work
    // starts — that also means the button cannot be pressed twice.
    setAsking(null);
    try {
      // After any save still on its way, which would write the plan back.
      await inTurn(plan.id, () => api.deletePlan(plan.id));
      lastPicked.delete(plan.id);
      await load();
      toast({ kind: "success", title: `Deleted ${plan.name}` });
    } catch (e) {
      reportError(`Could not delete ${plan.name}`, e);
    }
  }

  return (
    <>
      <header className={styles.header}>
        <div>
          <h1 className={styles.heading}>Plans</h1>
          {/* The one sentence that says what a plan is lived only in the empty
              state, so it disappeared the moment somebody made one and was
              never readable again. It is here now, which makes this the
              screen's one explanation: the empty state said the same thing a
              second time, in longer words, just below it.

              Read out of the glossary rather than typed here, because the
              same two sentences are now also a row in Settings → Words Geode
              uses. Two copies of a definition is the thing this comment is
              about, one level up. */}
          <p className={styles.lede}>
            {term("Plan").short} {term("Plan").more}
          </p>
        </div>
        {/* Quiet while the page below is offering the same thing, the way
            Library and Servers are: one primary per screen, and the one in
            the middle of the page is the one with the explanation attached.
            `!== 0` rather than `> 0` so the loading page, which offers
            nothing, keeps the only button it has as the primary. A page whose
            read failed offers nothing either — its one button is Try again —
            so it counts with the loading page rather than with the empty
            one. */}
        <button
          className={clsx(
            "btn",
            (plans?.length !== 0 || plansError !== null) && "btn-primary",
          )}
          onClick={create}
          disabled={creating}
          data-offer
        >
          {creating ? <Loader2 size={14} className="spin" /> : <Plus size={14} />}
          New plan
          <kbd className={styles.newKey}>{actionHint("newThing")}</kbd>
        </button>
      </header>

      <div className={styles.scroll}>
        {plans === null ? (
          <div className={styles.grid}>
            {Array.from({ length: 3 }, (_, i) => (
              <div key={i} className="skeleton" style={{ height: 116 }} />
            ))}
          </div>
        ) : plansError ? (
          /* Before the empty state, because they are different claims and only
             one of them is ours to make. Library and Servers, the other two
             list screens in the sidebar, say it this way already; this was the
             third and was missed. What makes it worth the same words: the
             empty state's one button starts a plan, and `create()` names it
             after the length of a list nobody managed to read — so a failed
             read invites somebody to collect an evening's mods again and
             calls the result "Plan 1" while "Plan 1" is already on disk. */
          <div className={styles.empty}>
            <TriangleAlert size={40} className={styles.emptyIcon} />
            <h2>Could not read your plans</h2>
            <p>
              Which is not the same as having none. Nothing has been changed or
              removed — the list could not be read, so what is in it is unknown.
            </p>
            {/* On its own line because it is the backend's sentence, not this
                screen's: a refusal that states a fact is a lowercase fragment
                with no full stop, which runs into the next sentence if it is
                set inline. */}
            <p className={styles.why}>{plansError}</p>
            <button className="btn" onClick={() => void load()}>
              Try again
            </button>
          </div>
        ) : plans.length === 0 ? (
          // What the subtitle above does not already say, and nothing more.
          // The explanation was here a second time, in longer words, and it
          // is in the header now. The button was taken away with it, which
          // left this page describing one — "New plan, at the top of this
          // screen, starts one" — a sentence that only existed because there
          // was nothing here to press. Library and Servers resolve the same
          // two-primaries problem the other way round, and that is the one
          // copied here: the button is on the page it belongs to and the
          // header's goes quiet.
          <div className={styles.empty}>
            <ClipboardList size={40} className={styles.emptyIcon} />
            <h2>Plan a pack before you build it</h2>
            <p>
              Add mods to it as you come across them, and build it into an
              instance or a server once the list is settled.
            </p>
            <button
              className="btn btn-primary"
              onClick={create}
              disabled={creating}
            >
              Create your first plan
            </button>
          </div>
        ) : (
          <div className={styles.grid}>
            {plans.map((plan) => (
              <article key={plan.id} className={styles.card}>
                <button
                  className={styles.cardBody}
                  onClick={() => navigate({ view: "plan", id: plan.id })}
                  data-menu-label="Open"
                >
                  <h3 className={styles.cardName}>{plan.name}</h3>
                  <p className={styles.cardMeta}>
                    <Package size={11} />
                    {plan.mods.length} mod{plan.mods.length === 1 ? "" : "s"}
                    <span className={styles.dot} />
                    {/* "Last edited", the shape the Library card's "Last
                        played" and the Servers card's "Last started" already
                        use for the same fact. This was the third of three and
                        the only lowercase one. */}
                    Last edited {relativeTime(plan.updatedAt)}
                  </p>
                  {plan.notes.trim() && (
                    <p className={styles.cardNotes}>{plan.notes}</p>
                  )}
                </button>
                <button
                  className={styles.remove}
                  onClick={() => setAsking(plan)}
                  title={`Delete ${plan.name}`}
                  aria-label={`Delete ${plan.name}`}
                >
                  <Trash2 size={14} />
                </button>
              </article>
            ))}
          </div>
        )}
      </div>

      {/* A plan is an evening's collecting and there is nothing anywhere that
          could put it back, so the trash icon asks rather than acts — and it
          says how many mods are on the one it is asking about, because the
          cards are small and a press can land on the wrong name. */}
      {asking && (
        <Modal
          title={`Delete ${asking.name}?`}
          subtitle={
            asking.mods.length === 0
              ? "This removes the plan. It cannot be undone."
              : `This removes the plan and the ${asking.mods.length} mod${
                  asking.mods.length === 1 ? "" : "s"
                } collected on it. It cannot be undone.`
          }
          onClose={() => setAsking(null)}
          width={420}
          footer={
            <>
              <button className="btn" onClick={() => setAsking(null)}>
                Cancel
              </button>
              <button
                className="btn btn-danger"
                onClick={() => void remove(asking)}
              >
                Delete plan
              </button>
            </>
          }
        >
          <p className={styles.note}>
            A plan is only the list, so nothing was downloaded for it and no
            files are removed. Any instance or server you have already built
            from it has its own copy of the mods and is untouched.
          </p>
        </Modal>
      )}
    </>
  );
}
