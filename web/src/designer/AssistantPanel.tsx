import { Markdown } from "@astryxdesign/core/Markdown";
import { MessageSquarePlus, Undo2, X } from "lucide-react";
import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import { useAi } from "../session";
import { Button, canSubmit, IconButton, Loading } from "../ui";
import { notify } from "../ui/announce";
import { ask, revert, type Said, startAgain, stepBack, steps, stop, useAssistant } from "./assistant";
import { isDirty, useDesigner } from "./store";

const IDEAS = [
  "Build a sales report by month and region, with a chart and totals.",
  "Make this report look tidier, and keep its content.",
  "Add a parameter to choose the period.",
];

/** Builds and changes the report by conversation. */
export function AssistantPanel() {
  const { said, stop: working } = useAssistant();
  const state = useDesigner();
  const { data: ai } = useAi();
  const [text, setText] = useState("");
  const id = useId();
  const form = useRef<HTMLFormElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const close = () => useAssistant.setState({ open: false });
  useEffect(() => input.current?.focus(), []);

  // Follows the newest words, unless the person scrolled up to read.
  const follow = useRef(true);
  useEffect(() => {
    if (follow.current && log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [said]);

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key !== "Enter" || e.shiftKey) return;
    e.preventDefault();
    // Enter also confirms a word in Japanese or Chinese, which Safari only shows by this code.
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    form.current?.requestSubmit();
  };
  return (
    <aside
      className="assistant"
      aria-labelledby={`${id}-title`}
      onKeyDown={(e) => e.key === "Escape" && !working && close()}
    >
      <header>
        <h2 id={`${id}-title`}>Assistant</h2>
        <IconButton label="New conversation" small onClick={startAgain} disabled={said.length === 0}>
          <MessageSquarePlus size={16} aria-hidden />
        </IconButton>
        <IconButton label="Close the assistant" small onClick={close}>
          <X size={16} aria-hidden />
        </IconButton>
      </header>
      <div
        className="said"
        ref={log}
        role="log"
        aria-label="Conversation"
        // Read out once it is complete, and not word by word.
        aria-busy={working !== null}
        tabIndex={0}
        onScroll={({ currentTarget: at }) => {
          follow.current = at.scrollHeight - at.scrollTop - at.clientHeight < 40;
        }}
      >
        {said.length === 0 && (
          <>
            <p>
              Say what the report should show or what to change. You see the result at once, and nothing is saved until
              you save it.
            </p>
            <ul className="ideas">
              {IDEAS.map((idea) => (
                <li key={idea}>
                  <button
                    type="button"
                    onClick={() => {
                      setText(idea);
                      input.current?.focus();
                    }}
                  >
                    {idea}
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        {said.map((m, i) => (
          <Message key={m.id} said={m} working={working !== null && i === said.length - 1} />
        ))}
      </div>
      <div className="row wrap back">
        <Button
          kind="quiet"
          icon={<Undo2 size={14} aria-hidden />}
          onClick={stepBack}
          disabled={working !== null || state.past.length === 0}
        >
          Undo
        </Button>
        <Button
          kind="quiet"
          onClick={() => {
            revert();
            notify(`This is version ${state.baseVersion} again, as it was saved. Undo brings your changes back.`);
          }}
          disabled={working !== null || !state.saved || !isDirty(state)}
          hint={state.saved ? "Drops everything since you last saved" : "This report was never saved"}
        >
          Revert to last saved version
        </Button>
      </div>
      <form
        ref={form}
        onSubmit={(e) => {
          e.preventDefault();
          if (!canSubmit(e) || working || !text.trim()) return;
          follow.current = true;
          void ask(text.trim());
          setText("");
          // The button that was pressed goes away.
          input.current?.focus();
        }}
      >
        <label className="visually-hidden" htmlFor={id}>
          Message to the assistant
        </label>
        <textarea
          id={id}
          ref={input}
          rows={3}
          maxLength={10000}
          placeholder="What should the report show?"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
          aria-describedby={`${id}-note`}
        />
        <div className="row">
          <span className="hint grow" id={`${id}-note`}>
            {ai?.assistant &&
              `Uses ${ai.assistant.model}. Your messages and this report${ai.assistant.rows ? ", with rows of its data," : ""} are sent to ${ai.assistant.provider}. Check what it makes.`}
          </span>
          {working ? (
            <Button key="stop" onClick={stop}>
              Stop
            </Button>
          ) : (
            <Button key="send" type="submit" kind="primary" disabled={!text.trim()}>
              Send
            </Button>
          )}
        </div>
      </form>
    </aside>
  );
}

function Message({ said, working }: { said: Said; working: boolean }) {
  if (said.who === "person") {
    return (
      <p className="mine">
        <span className="visually-hidden">You: </span>
        {said.text}
      </p>
    );
  }
  const did = steps(said.did);
  return (
    <div className="answer">
      <span className="visually-hidden">Assistant: </span>
      {said.forgot && <p className="hint">The assistant no longer remembers what was said before this.</p>}
      {did.length > 0 && (
        <ul className="did">
          {did.map((step, i) => (
            <li key={i}>{step}</li>
          ))}
        </ul>
      )}
      {said.text && (
        <Markdown density="compact" headingLevelStart={3} isStreaming={working}>
          {said.text}
        </Markdown>
      )}
      {working && <Loading>Working…</Loading>}
      {said.failed && <p className="error-note">{said.failed}</p>}
      {said.failed && said.changed && <p className="hint">What it had changed until then is kept. You can undo it.</p>}
    </div>
  );
}
