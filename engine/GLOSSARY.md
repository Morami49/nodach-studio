# Glossary

Generated from the record by `scripts/glossary.py`. Don't edit this file: each term is a node on Studio's
Definitions planet (https://studio.nodach.com/#/home/definitions). Change a term with a new dated edit on its node, never
silently; every change is listed under Changes below. Then run `python3 scripts/glossary.py --write`.
CI fails while this file and the record differ.

## Names
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Nodach** | The whole ecosystem you reach from any device. Was 'Clanstack' (249.9: it is Nodach). |  | D-glossary-v2 | agreed |

## The two layers
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Fact** | Something that happened: a click, a screen change, speech, a grant, a revocation. Never edited, never branched. | `Layer::Fact` |  | agreed |
| **Intent** | Something someone decided, set, planned, proposed or noted. Branchable and mergeable. | `Layer::Intent` |  | agreed |
| **Ledger** | All facts. Each author keeps its own hash chain; a store accepts a fact only as the next link. | `Store (facts)` | fact | agreed |
| **Realm** | Real facts happened once, for everyone. Rehearsal facts were simulated on one record branch and are only visible there. | `Realm` | fact, rehearsal | agreed |
| **Rehearsal** | Facts simulated on one record branch and visible only there (rehearsal payments, a node in rehearsal). Replaces 'twin' (R-316). | `Realm::Rehearsal` | record-branch, D-glossary-v2 | agreed |

## The tree
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Tree** | All intents and the record branches they sit on, drawn as a graph. | `tree()` | intent, record-branch | agreed |
| **Branch** | Never used alone: say code branch (git) or record branch (Studio what-if). |  | code-branch, record-branch, D-glossary-v2 | agreed |
| **Record branch** | A line of intents on the record. Starts from a fork point (any intent) on its parent; main is the root. Studio's what-if. | `branch.create` | intent, D-glossary-v2 | agreed |
| **Code branch** | A git branch of this repository. Every change goes on one, with a PR. | `git` | D-glossary-v2 | agreed |
| **Head** | The latest intent(s) of a record branch. Two heads = two lanes wrote at once; normal, not an error. | `heads()` | record-branch, lane | agreed |
| **Horizon** | The moment a record branch's view of reality is pinned to. Real facts after it are hidden on that branch, except those recorded in its own lanes. None = live. | `Branch.horizon` | record-branch, fact | agreed |
| **Lane** | A live working session running on a record branch. Several lanes can run in parallel on one or many branches. | `lane.open / lane.close` | record-branch | agreed |
| **Path** | How work reaches people: the build path (code branch, PR, staging, production) and the use path (production, under switches). Replaces 'build lane / use lane' (R-318). |  | staging, switch, D-glossary-v2 | agreed |
| **View** | The state of a record branch, or of any single point, rebuilt from its intents plus the facts visible to it. | `view(), view_at()` | record-branch | agreed |
| **Resume** | Start a new record branch at a past point, with its own lane, and carry on from there. | `Story S1` | record-branch, lane | agreed |
| **Merge** | Bring one record branch's intents into another. Recorded as an intent, with every answer you gave. | `branch.merge` | record-branch | agreed |
| **Key type** | The first segment of a setting's key (mode/..., handoff/..., privacy/..., note/...). It decides the merge rule. | `key_type()` | merge-rule | agreed |
| **Merge rule** | Per key type: auto (merges by itself, latest wins) or ask (you settle it). Stored as a setting, policy/merge/<type>, so it is versioned per record branch. | `default_policy()` | merge | agreed |
| **Conflict** | Both sides changed the same ask setting differently since they split. | `Conflict` | merge-rule | agreed |
| **Switch** | A record branch shown to an audience on production before merge, with an owner, an audience ladder and an end date. Re-templating is a switch on a template. |  | record-branch, template, D-switches, D-glossary-v2 | agreed |
| **Relay** | Where a node's outside calls go while it's in rehearsal: Nodach test payments (staging), the owner's own sandbox, or none (pure rehearsal). |  | rehearsal, staging, D-switches, D-glossary-v2 | agreed |
| **Staging** | The build path's test site (https://staging.nodach.com/studio), plus the engine room that runs Nodach test payments for relays. | `hub-staging` | D-switches, D-glossary-v2 | agreed |
| **Creation** | Anything a stakeholder makes with capabilities in production: a flow, a layout, a Brief, an invoice template. Made on the use path, under a switch, on a record branch. In time, capabilities themselves become creations (354a). |  | capability, stakeholder, switch, path | agreed |
| **Capability** | An underlying function of Nodach: a new kind of thing or power that creations are made with (switches, relays, record branches, money). Built today through the build path and tested on staging; later made by stakeholders as creations themselves, inside production (354a). Before 8 Dec 2026 this word meant what is now called permission. |  | permission, path, creation | agreed |

## Who
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Stakeholder** | Any person, organisation or agent with a place on the map. Agents are stakeholders: each has its own profile, with grants per Brief approved by whoever owns the place it works in, never by another agent (354c a, 355c a). |  | actor, identity, BQ-agent-profiles | agreed |
| **Identity** | A person or organisation: a signing key with a genesis fact. Needs no blockchain. | `identity.genesis` |  | agreed |
| **Sub-identity** | A key acting for an identity with limited powers (e.g. ext:chatgpt, a venture, a role). | `Role::SubIdentity` | identity | agreed |
| **Device** | A machine or browser with its own key (laptop, Oracle VM, phone). | `Role::Device` | identity | agreed |
| **Grant** | A fact by which a key gives another key some capabilities. You can't grant what you don't hold. | `grant` | capability, fact | agreed |
| **Permission** | What a key may do: fact.write, intent.write, branch, merge, grant, or *. A grant gives permissions; you can't grant what you don't hold. Called 'capability' until 8 Dec 2026. | `cap_covers() (code keeps the old name until the next engine change)` | capability, grant, R-261208-357 | agreed |
| **Revoke** | A fact ending a grant from that moment on. | `revoke` | grant | agreed |
| **Approval route** | Who must approve what, in what order, for which devices and sub-identities. Kept as intents (flow/...), so it can be branched and merged. Was v1's 'Flow' (319b a). | `planned` | identity, D-glossary-v2 | agreed |
| **Flow** | Any chain of steps on the map (a payment flow, a delivery chain). Who must approve what is an approval route (319b a). |  | approval-route, D-glossary-v2 | agreed |
| **Actor** | Anyone or anything that produces events: human, agent, outside AI, screen, system. | `ActionMap` |  | agreed |
| **Mode** | observe / suggest / act, per actor and per handed-off step. Proposed (3 Nov, never answered): shorthand for a grant on steps. | `ActionMap` | actor | agreed |

## Where
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Node** | Anything on the map: a decision, a question, a term, a step. A running copy of the core is a peer (v1 called that a node). |  | planet, peer, CON-world-model, D-glossary-v2 | agreed |
| **Peer** | Any running copy of the core: a laptop app, a VM service, a browser tab. A peer holds one or more device keys. |  | device, D-glossary-v2 | agreed |
| **Hub** | A peer that stores and serves the record for others. | `hub/` | peer | agreed |
| **Origin** | The peer or key that first wrote an event. Proposed: becomes author chain. |  | author-chain | agreed |
| **Surface** | A screen or virtual screen where actions happen. |  |  | agreed |
| **Sync** | Swap missing events in any order; every one is re-checked on arrival. |  |  | agreed |
| **Anchor** | Publishing one fingerprint of the log somewhere public, with no data. Optional, later. |  |  | agreed |
| **Shared ledger** | The ledger replicated across several identities' hubs, signed by each, with no fees (D-029). |  | ledger, hub | agreed |

## The map
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Galaxy** | The whole map you travel in Studio: every system you can read. | `worldModel()` | CON-world-model | agreed |
| **System** | Home, or one teamspace, on the Galaxy. | `worldModel()` | galaxy | agreed |
| **Planet** | A group of nodes inside a system: Members, Roles, Money, Definitions, one planet per node type. | `worldPlanets()` | system | agreed |

## ActionMap terms
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Step** | One action in a recorded process, drawn on the map. | `actionmap/` |  | agreed |
| **Map (ActionMap)** | The live process map a recording turns into. | `actionmap/` |  | agreed |
| **Hand-off** | Giving a step to an agent or outside AI, in a mode. Proposed new name: delegation. | `actionmap/` | mode | agreed |
| **Proposal** | A step or change an actor suggests; you approve or reject it. | `actionmap/` |  | agreed |
| **Decision** | What you settled about a proposal or question; kept as an intent. | `actionmap/` |  | agreed |
| **Kill switch** | Pause everything at once ("pause everything" / "resume"). | `actionmap/` |  | agreed |
| **Private list** | Apps and windows that are never recorded. | `actionmap/` |  | agreed |
| **Share level** | local / shareable / public. | `actionmap/` |  | agreed |
| **Context pack** | A paste-able summary of the map for a chat-only AI; its reply comes back through Import. | `actionmap/` |  | agreed |

## Proposed, not yet agreed
| Term | Meaning | In code | Links | Status |
|---|---|---|---|---|
| **Scope** | Who a fact or intent is visible to and synced with: me, a device set, a group, public. Each scope has its own encryption key, handed out by grants. Why: A shared ledger must not leak private facts. Q35. |  |  | proposed |
| **Charter** | The rules about changing rules: who may change grants, merge rules, scopes, membership, and with what approval. Kept as charter/... intents. Why: Merge rules and approval routes are themselves changeable. Q34. |  |  | proposed |
| **Group / Community** | An identity whose members act together under a charter. Why: D-032 named groups; not yet defined. |  |  | proposed |
| **Recovery** | How an identity gets back control after losing keys (other devices, trusted people, backup phrase). Why: Key loss = lockout. Q32. |  |  | proposed |
| **Author chain** | One key's own hash chain of facts. Replaces origin. Why: Two names for one idea. |  |  | proposed |
| **Adapter** | Native code at the edges a browser can't do: desktop capture, acting on screen, mic/speaker. Why: Rust/WASM can't reach these (D-026). |  |  | proposed |
| **Bystander** | A person who appears in recorded facts but isn't a user. Has consent rights, holds no keys. Why: Needed before recording others. |  |  | proposed |
| **Conformance suite** | Language-neutral test cases (events in, expected views out) that every port must pass. Why: Rewrite safety (D-030). |  |  | proposed |
| **Chain link** | A signed statement tying an identity key to a blockchain wallet. Why: Q36. |  |  | proposed |
| **Core** | Nodach's technical base (was 'foundation'). Placeholder name. |  |  | proposed |
| **App** | Something built on the core. ActionMap is the first. |  | core | proposed |
| **Pool** | All compute, storage and network your authorised peers and providers offer, used as one. |  |  | proposed |
| **Provider** | An outside platform that adds capacity (Oracle, Groq, Gemini, GitHub...), on its own free or paid tier. |  |  | proposed |
| **Placement rule** | Where a piece of data or work may run, set by its scope (e.g. private -> own devices only). |  | scope | proposed |
| **Cascade** | The order that decides which setting wins when device, account, sub-account and group settings disagree. |  |  | proposed |
| **Lock** | A charter mark that stops a lower level overriding a setting. |  | charter | proposed |
| **Template** | A reusable bundle of charter, approval routes, scopes, maps and layout. Re-templating is a switch on it. |  | switch | proposed |
| **Continuity** | Carrying on the same work on another device. |  |  | proposed |
| **Delegation** | Proposed new name for ActionMap's hand-off (giving a step to an agent). |  | hand-off | proposed |
| **Assurance level** | How much proof an action needs: silent, quarantine, witness, two-device confirm. |  |  | proposed |
| **Trust signal** | What sets the assurance level: known device, usual network, sensitivity of the action, anything unusual. |  | assurance-level | proposed |
| **Escalation** | Raising the assurance level for one action; always logged with its reason. |  | assurance-level | proposed |
| **Replication minimum** | The fewest peers that must hold a piece of data, so no single device or provider can lose it. |  |  | proposed |

## Changes

- 2026-12-08 **Capability**: meaning was “fact.write, intent.write, branch, merge, grant, or *.”; section was “Who”; in code was “cap_covers()” (355a a: the old meaning is now DEF-permission)

79 terms. Sources: 354a/355a a, 2026-12-08, 354a/355c a, 2026-12-08, 355a a, 2026-12-08, CON-world-model, D-glossary-v2, 2026-11-29, GLOSSARY proposal round 2, 2026-11-03, GLOSSARY proposal, 2026-11-03, GLOSSARY v1, 2026-11-02.
