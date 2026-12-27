import { Check, Copy, History, LogOut, Trash2, UserPlus, UserRoundX, Users, X } from "lucide-react";
import { type ReactNode, useState } from "react";
import { call, errorOf } from "../lib/bridge";
import { when } from "../lib/format";
import { describeInvite, isOpen, mayEdit, members, nameOf, places, ROLES, roleIn } from "../lib/shares";
import { ask, attempt, copyText, setStore, toast, useStore } from "../lib/store";
import type { Doc, JoinRequest, Role, Share, ShareState } from "../lib/types";
import { Button, IconButton, Modal, Segmented, SelectField, Switch, TextArea, TextField } from "../ui/kit";

const STATES: Record<ShareState["state"], string> = {
  connecting: "Connecting",
  online: "Up to date",
  offline: "Offline. You can go on working, and changes are sent later.",
  waiting: "Waiting for an owner to let you in",
  refused: "Not accepted",
  problem: "Something is wrong",
  ended: "",
};

const roleOptions = (Object.keys(ROLES) as Role[]).map((value) => ({ value, label: ROLES[value].label }));

type Title = (text: string, about?: ReactNode, action?: ReactNode) => ReactNode;

export function Shares({ doc, title }: { doc: Doc; title: Title }) {
  const [joining, setJoining] = useState(false);
  const [chosen, setChosen] = useState<string | null>(null);
  const current = doc.shares.find((s) => s.id === chosen) ?? doc.shares[0];
  return (
    <>
      {title(
        "Shared vaults",
        "Connections that several people have. What one adds, changes or removes reaches everyone.",
        <>
          <Button onClick={() => setJoining(true)}>Join with an invite</Button>
          <Button tone="primary" onClick={() => setStore({ sharing: { folder: null } })}>
            <Users size={14} />
            New shared vault
          </Button>
        </>,
      )}
      {doc.shares.length > 1 && (
        <Segmented
          label="Shared vault"
          value={current.id}
          options={doc.shares.map((s) => ({ value: s.id, label: nameOf(doc, s.id) }))}
          onChange={setChosen}
        />
      )}
      {current ? (
        <One key={current.id} doc={doc} share={current} />
      ) : (
        <p className="note">
          A shared vault lives on a small server that you run yourself. Everything is encrypted before it leaves this
          computer, so the server cannot read it. If someone sent you an invite, all you need is that.
        </p>
      )}
      {joining && <Join doc={doc} onClose={() => setJoining(false)} />}
    </>
  );
}

function One({ doc, share }: { doc: Doc; share: Share }) {
  const state = useStore((s) => s.shares[share.id]);
  const [inviting, setInviting] = useState(false);
  const [story, setStory] = useState<Step[] | null>(null);
  const role = roleIn(share);
  const owner = role === "owner";
  const name = nameOf(doc, share.id);
  const everyone = members(share);
  const invites = Object.entries(share.roster.invites).filter(([, i]) => isOpen(i));
  const kind = state?.state ?? "connecting";
  const run = (method: string, params: object = {}) => attempt(() => call(method, { id: share.id, ...params }));

  const setRole = async (id: string, next: Role) => {
    const me = id === share.me;
    if (me && owner) {
      const message = "You can then no longer decide about members, and only another owner can change that.";
      if ((await ask({ title: "Give up being an owner?", message, confirm: "Give it up", danger: true })) === null)
        return;
    }
    await run("share.role", { person: id, role: next });
  };
  const remove = async (id: string, who: string) => {
    const message =
      "Everything from this shared vault disappears from their app, and the key is changed. Passwords they have already seen or used should be changed on the servers.";
    if ((await ask({ title: `Remove ${who}?`, message, confirm: "Remove", danger: true })) !== null)
      await run("share.remove", { person: id });
  };
  const leave = async () => {
    const answer = await ask({
      title: share.waiting ? "Stop waiting?" : `Leave ${name}?`,
      message: share.waiting ? undefined : "Its entries disappear from this vault. The others keep them.",
      confirm: share.waiting ? "Stop" : "Leave",
      danger: true,
    });
    if (answer !== null) await end("share.leave");
  };
  const dissolve = async () => {
    const message = "It ends for everyone, and the server deletes its content. You keep the entries as your own.";
    if ((await ask({ title: `Delete ${name} for everyone?`, message, confirm: "Delete", danger: true })) !== null)
      await end("share.delete", { keep: true });
  };
  const end = async (method: string, params: object = {}) => {
    try {
      await call(method, { id: share.id, ...params });
    } catch (e) {
      const { code, message } = errorOf(e);
      if (code === "cancelled") return;
      // Someone who loses the server for good must still be able to go.
      const answer = await ask({
        title: "The server does not go along",
        message: `${message} You can end it on this computer only and keep the entries as your own. For the others you stay in the list until an owner removes you.`,
        confirm: "End it here",
        danger: true,
      });
      if (answer !== null) await run("share.leave", { keep: true, force: true });
    }
  };

  return (
    <>
      <div className="share-head">
        <span className={`dot share-${kind}`} />
        <div className="grow">
          <div>{state?.message || STATES[kind]}</div>
          <div className="faint ellipsis">
            {name} on {new URL(share.server).host}
            {role && ` · ${ROLES[role].label}`}
          </div>
        </div>
        {(kind === "offline" || kind === "problem") && (
          <Button onClick={() => run("share.connect")}>Connect again</Button>
        )}
        {!share.waiting && (
          <Button onClick={async () => setStory(story ? null : ((await run("share.activity"))?.toReversed() ?? null))}>
            <History size={14} />
            {story ? "Hide the activity" : "Activity"}
          </Button>
        )}
        {owner && (
          <Button tone="primary" onClick={() => setInviting(true)}>
            <UserPlus size={14} />
            Invite
          </Button>
        )}
      </div>
      {state?.stuck && (
        <p className="note" role="alert">
          {state.stuck} Everything else is up to date.
        </p>
      )}
      {story && <Story steps={story} />}
      {share.waiting && (
        <p className="note">
          An owner of {name} sees your request with the code <strong className="selectable">{share.code}</strong>. They
          can compare it with you on the phone to be sure that it is really you.
        </p>
      )}
      {!!state?.requests?.length && (
        <section className="setting-group">
          <h2>Waiting for you</h2>
          <div className="list">
            {state.requests.map((r) => (
              <RequestRow key={r.id} request={r} run={run} />
            ))}
          </div>
          <p className="hint">
            Compare the code with the person on the phone. It is the same on both sides only if nobody is in between.
          </p>
        </section>
      )}
      {!share.waiting && (
        <section className="setting-group">
          <h2>Members</h2>
          <div className="list">
            {everyone.map((m) => (
              <div key={m.id} className="list-row">
                <Users size={16} className="icon" />
                <div className="grow">
                  <div className="ellipsis">
                    {m.name}
                    {m.id === share.me && <span className="faint"> (you)</span>}
                  </div>
                  <div className="faint">
                    since {when(m.since)} · code {m.code}
                  </div>
                </div>
                {owner ? (
                  <select
                    className="select small"
                    aria-label={`Role of ${m.name}`}
                    value={m.role}
                    onChange={(e) => void setRole(m.id, e.target.value as Role)}
                  >
                    {roleOptions.map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="muted">{ROLES[m.role].label}</span>
                )}
                {owner && m.id !== share.me && (
                  <IconButton label={`Remove ${m.name}`} onClick={() => void remove(m.id, m.name)}>
                    <UserRoundX size={15} />
                  </IconButton>
                )}
              </div>
            ))}
          </div>
        </section>
      )}
      {owner && invites.length > 0 && (
        <section className="setting-group">
          <h2>Open invites</h2>
          <div className="list">
            {invites.map(([id, invite]) => (
              <div key={id} className="list-row">
                <UserPlus size={16} className="icon" />
                <div className="grow">
                  <div>{ROLES[invite.role].label}</div>
                  <div className="faint">{describeInvite(invite)}</div>
                </div>
                {id in share.invites && (
                  <IconButton
                    label="Copy the invite"
                    onClick={async () => {
                      const code = await run("share.code", { invite: id });
                      if (code) await copyText(code, "Invite copied.");
                    }}
                  >
                    <Copy size={15} />
                  </IconButton>
                )}
                <IconButton label="Withdraw the invite" onClick={() => void run("share.revoke", { invite: id })}>
                  <Trash2 size={15} />
                </IconButton>
              </div>
            ))}
          </div>
        </section>
      )}
      <section className="setting-group">
        <div className="row">
          <Button onClick={leave}>
            <LogOut size={14} />
            {share.waiting ? "Stop waiting" : "Leave"}
          </Button>
          {owner && (
            <Button tone="danger" onClick={dissolve}>
              Delete for everyone
            </Button>
          )}
        </div>
      </section>
      {inviting && <InviteDialog share={share} name={name} onClose={() => setInviting(false)} />}
    </>
  );
}

function RequestRow({
  request,
  run,
}: {
  request: JoinRequest;
  run: (method: string, params?: object) => Promise<unknown>;
}) {
  const [role, setRole] = useState<Role>(request.role);
  const [busy, setBusy] = useState(false);
  const answer = async (method: string, params: object = {}) => {
    setBusy(true);
    await run(method, { person: request.id, ...params });
    setBusy(false);
  };
  return (
    <div className="list-row">
      <UserPlus size={16} className="icon" />
      <div className="grow">
        <div className="ellipsis">{request.name}</div>
        <div className="faint">
          code <strong className="selectable">{request.code}</strong> · {when(request.at)}
        </div>
      </div>
      <select
        className="select small"
        aria-label={`Role for ${request.name}`}
        value={role}
        onChange={(e) => setRole(e.target.value as Role)}
      >
        {roleOptions.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <Button tone="primary" disabled={busy} onClick={() => answer("share.approve", { role })}>
        <Check size={14} />
        Let in
      </Button>
      <IconButton label={`Decline ${request.name}`} disabled={busy} onClick={() => answer("share.refuse")}>
        <X size={15} />
      </IconButton>
    </div>
  );
}

type Step = { at: number; by: string | null; what: string; whom: string | null; role: Role | null };

function tell({ by, what, whom, role }: Step): string {
  const as = role ? ` (${ROLES[role].label.toLowerCase()})` : "";
  switch (what) {
    case "create":
      return `${by} created the shared vault`;
    case "invite":
      return `${by} made an invite${as}`;
    case "revoke":
      return `${by} withdrew an invite`;
    case "add":
      return by ? `${by} let ${whom} in${as}` : `${whom} joined with an invite${as}`;
    case "role":
      return `${by} changed the role of ${whom}${as}`;
    case "remove":
      return `${by} removed ${whom}`;
    case "leave":
      return `${by} left`;
    case "rotate":
      return `${by}'s app changed the key`;
    default:
      return `${by} deleted the shared vault`;
  }
}

const Story = ({ steps }: { steps: Step[] }) => (
  <div className="list story">
    {steps.map((s, i) => (
      <div key={i} className="list-row">
        <span className="grow">{tell(s)}</span>
        <span className="faint">{when(s.at)}</span>
      </div>
    ))}
  </div>
);

/** The frame of the dialogs here: one form, one error, and no second click while it works. */
function Form({
  label,
  about,
  confirm,
  onClose,
  submit,
  children,
}: {
  label: string;
  about?: ReactNode;
  confirm: string;
  onClose: () => void;
  submit: () => Promise<string | undefined>;
  children: ReactNode;
}) {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  // Closing would not stop what has begun, so it is not offered before there is an answer.
  const close = () => !busy && onClose();
  return (
    <Modal label={label} onClose={close}>
      <form
        className="dialog"
        style={{ width: 540 }}
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          setBusy(true);
          setError("");
          try {
            setError((await submit()) ?? "");
          } catch (e) {
            const { code, message } = errorOf(e);
            if (code !== "cancelled") setError(message);
          }
          setBusy(false);
        }}
      >
        <div className="head">
          <h2>{label}</h2>
          {about && <p className="muted">{about}</p>}
        </div>
        <div className="content" style={{ maxHeight: "66vh" }}>
          {children}
          {error && (
            <div className="error" role="alert">
              {error}
            </div>
          )}
        </div>
        <div className="actions">
          <span className="grow" />
          <Button disabled={busy} onClick={close}>
            Cancel
          </Button>
          <Button type="submit" tone="primary" disabled={busy}>
            {confirm}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

const knownAs = (doc: Doc) => {
  const share = doc.shares.find((s) => s.roster.members[s.me]);
  return share?.roster.members[share.me].name ?? "";
};

/** Makes a new shared vault, from an existing folder or empty. */
export function NewShare() {
  const sharing = useStore((s) => s.sharing);
  const doc = useStore((s) => s.doc);
  return sharing && doc ? <Create key={sharing.folder?.id ?? ""} doc={doc} folder={sharing.folder} /> : null;
}

function Create({ doc, folder }: { doc: Doc; folder: Doc["nodes"][number] | null }) {
  const existing = folder ? doc.shares.filter((s) => mayEdit(doc, s.id)) : [];
  const [into, setInto] = useState("");
  const [name, setName] = useState(folder?.name ?? "");
  const [server, setServer] = useState(doc.shares[0] ? new URL(doc.shares[0].server).host : "");
  const [key, setKey] = useState("");
  const [me, setMe] = useState(knownAs(doc));
  const [logins, setLogins] = useState(false);
  const close = () => setStore({ sharing: null });
  const submit = async () => {
    if (!into && !(name.trim() && server.trim() && key.trim() && me.trim())) return "Fill in all the fields.";
    const id = into || (await call<string>("share.create", { name, server, key, me }));
    if (folder) {
      try {
        await call("share.fill", { id, folder: folder.id, logins });
      } catch (e) {
        // The shared vault exists by now. Another try only has to move the folder.
        setInto(id);
        throw e;
      }
    }
    close();
    if (into) toast(`${folder?.name} is now in ${nameOf(doc, into)}.`, "ok");
    else setStore({ section: "shares" });
    return undefined;
  };
  return (
    <Form
      label={folder ? `Share ${folder.name}` : "New shared vault"}
      about={folder ? undefined : "It appears as a folder, and everything you put into it is shared."}
      confirm={folder ? "Share" : "Create"}
      onClose={close}
      submit={submit}
    >
      {(existing.length > 0 || into) && (
        <SelectField
          label="Where"
          value={into}
          options={[{ value: "", label: "A new shared vault" }, ...places(doc)]}
          onChange={setInto}
        />
      )}
      {!into && (
        <>
          <TextField label="Name" autoFocus={!folder} value={name} placeholder="Operations" onChange={setName} />
          <TextField label="Your name, as the others see it" value={me} onChange={setMe} autoFocus={!!folder} />
          <TextField
            label="Address of the server"
            mono
            value={server}
            placeholder="postern.example.com"
            hint="Your own postern-server. The documentation shows how to start one in a minute."
            onChange={setServer}
          />
          <TextField
            label="Key of the server"
            mono
            value={key}
            hint="The server shows it when it starts. It is needed only to create shared vaults, not to join one."
            onChange={setKey}
          />
        </>
      )}
      {folder && (
        <Switch
          label="Share the logins too"
          hint="Everyone who joins can then use them, and could read the passwords. Otherwise yours stay with you, and the others are asked for theirs. PAM systems are shared without your account."
          checked={logins}
          onChange={setLogins}
        />
      )}
    </Form>
  );
}

function Join({ doc, onClose }: { doc: Doc; onClose: () => void }) {
  const [code, setCode] = useState("");
  const [me, setMe] = useState(knownAs(doc));
  const submit = async () => {
    if (!code.trim() || !me.trim()) return "Paste the invite and enter your name.";
    const { name } = await call<{ name: string }>("share.read", { code });
    const joined = await call<{ waiting: boolean }>("share.join", { code, me });
    onClose();
    toast(joined.waiting ? `An owner of ${name} has to let you in.` : `You are in ${name} now.`, "ok");
    return undefined;
  };
  return (
    <Form label="Join a shared vault" confirm="Join" onClose={onClose} submit={submit}>
      <TextArea
        label="Invite"
        mono
        rows={4}
        placeholder="postern-invite-1…"
        value={code}
        onChange={setCode}
        hint="Whoever has an invite can use it, so treat it like a password."
      />
      <TextField label="Your name, as the others see it" value={me} onChange={setMe} />
    </Form>
  );
}

function InviteDialog({ share, name, onClose }: { share: Share; name: string; onClose: () => void }) {
  const [role, setRole] = useState<Role>("viewer");
  const [approval, setApproval] = useState(true);
  const [many, setMany] = useState(false);
  const [days, setDays] = useState("7");
  const [code, setCode] = useState("");
  // Whoever decides about members should never get in without being looked at.
  const asks = approval || role === "owner";
  if (code)
    return (
      <Modal label="The invite" onClose={onClose}>
        <div className="dialog" style={{ width: 540 }}>
          <div className="head">
            <h2>Send this to {many ? "the people you invite" : "the person you invite"}</h2>
            <p className="muted">
              They paste it in Postern under Settings, Shared vaults, Join with an invite.{" "}
              {asks ? "You are then asked to let them in." : "Whoever has it gets in, so send it on a safe way."}
            </p>
          </div>
          <div className="content">
            <pre className="code selectable">{code}</pre>
          </div>
          <div className="actions">
            <span className="grow" />
            <Button onClick={onClose}>Close</Button>
            <Button tone="primary" onClick={() => copyText(code, "Invite copied.")}>
              <Copy size={14} />
              Copy
            </Button>
          </div>
        </div>
      </Modal>
    );
  return (
    <Form
      label={`Invite to ${name}`}
      confirm="Create the invite"
      onClose={onClose}
      submit={async () => {
        const params = { id: share.id, role, approval: asks, uses: many ? 0 : 1, days: Number(days) };
        setCode(await call<string>("share.invite", params));
        return undefined;
      }}
    >
      <SelectField
        label="Role"
        value={role}
        options={roleOptions}
        hint={ROLES[role].may}
        onChange={(value) => setRole(value as Role)}
      />
      <div className="field">
        <span className="label">Who gets in</span>
        <Segmented
          label="Who gets in"
          value={asks ? "ask" : "direct"}
          options={[
            { value: "ask", label: "I approve everyone" },
            { value: "direct", label: "The invite is enough" },
          ]}
          onChange={(value) => setApproval(value === "ask")}
        />
      </div>
      {role === "owner" && <p className="hint">Owners always need your approval.</p>}
      <Switch label="For more than one person" hint="Otherwise it works once." checked={many} onChange={setMany} />
      <SelectField
        label="Valid for"
        value={days}
        options={[
          { value: "1", label: "One day" },
          { value: "7", label: "A week" },
          { value: "30", label: "A month" },
          { value: "0", label: "Until I withdraw it" },
        ]}
        onChange={setDays}
      />
    </Form>
  );
}

/** Where a credential, provider or snippet belongs. Nothing to choose without a shared vault. */
export function ShareField({
  doc,
  value,
  onChange,
}: {
  doc: Doc;
  value: string | null;
  onChange: (share: string | null) => void;
}) {
  const options = places(doc);
  if (!options.length && !value) return null;
  if (value && !options.some((o) => o.value === value)) options.push({ value, label: nameOf(doc, value) });
  return (
    <SelectField
      label="Belongs to"
      value={value ?? ""}
      options={[{ value: "", label: "Only my vault" }, ...options]}
      hint={value ? `Everyone in ${nameOf(doc, value)} can use it, and could read what is in it.` : undefined}
      onChange={(share) => onChange(share || null)}
    />
  );
}

export const ShareTag = ({ doc, share }: { doc: Doc; share: string | null }) =>
  share ? (
    <span className="tag" title={`Shared in ${nameOf(doc, share)}`}>
      <Users size={11} />
      {nameOf(doc, share)}
    </span>
  ) : null;
