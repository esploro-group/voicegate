# voicegate: voice AI for regulated finance, inside your cloud

Status: plan, last revised 2026-12-29. A summary of the phases is in [ROADMAP.md](../ROADMAP.md).

voicegate is the **voice AI layer for regulated finance**. A firm deploys it inside its own Azure, AWS or GCP account, and every voice interaction passes through one gate that records it, checks policy and keeps verifiable evidence. That covers compliance recording, transcription, voice analytics and gated voice agents. Recordings, transcripts, models and keys never leave the firm's tenancy.

The existing Rust code is kept and reused: the API gateway, the control plane, and the GPU and CPU ASR workers with their audio pipeline, NLP and post-processing. What changes is capture, storage guarantees, retention, identity and deployment.

## 1. The problem it solves

Firms that deal with clients or trade must record and keep certain calls and electronic communications, find them on request, and show that nobody has changed them. Examples of the duties involved:

| Regime | Duty (to be confirmed per firm with its compliance team) |
|---|---|
| UK | FCA COBS 11.8 recording of relevant conversations and communications; retention of 5 years, or 7 where the FCA asks |
| EU | MiFID II Art 16(7) and Delegated Regulation 2017/565 Art 76 |
| US | SEC 17a-4 (non-rewriteable, non-erasable storage or an audit-trail alternative), FINRA 3110 and 4511, CFTC 1.31 and 1.35 |
| Australia | ASIC market integrity rules and the record-keeping duties of licensees |
| Singapore | MAS record-keeping and conduct expectations for dealing and advisory activity |

voicegate does not decide what a firm must record. It gives the firm policy controls, and the evidence that those policies ran.

## 2. What it does

1. **Capture**, through connectors that run in the firm's network:
   - SIP and SIPREC from the firm's PBX or session border controller.
   - Microsoft Teams policy-based compliance recording, through a Graph recording bot.
   - Zoom, and WebRTC softphones.
   - Trading turrets, through their vendor recording interfaces.
   - Mobile recording through the carrier.
   - Bulk upload for legacy archives.
2. **Store, immutably:**
   - The object store is in WORM mode: S3 Object Lock in compliance mode, Azure immutable blob storage with time-based retention, or GCS bucket lock with a retention policy.
   - Each object is encrypted with the firm's own key (CMEK, KMS or Key Vault).
3. **Chain of custody:**
   - Every recording, transcript and access event goes into an append-only, hash-chained ledger. It uses the same canonical JSON and `record_sha256` scheme as esploro-group's regulog (esploro-group/regulog#127) and closegate's audit chain.
   - `voicegate verify` checks the chain and the object hashes.
4. **Transcribe:**
   - The existing ASR workers (Whisper family, GPU or CPU), with diarisation, speaker labels mapped to directory identities, word timings and confidence.
   - Models are chosen per firm and run inside the tenancy. No audio is sent to any outside API.
5. **Redact:**
   - A "pause and resume" capture mode, plus transcript and audio redaction for card numbers (PCI DSS) and other sensitive items, through regulus.
   - The original is kept under legal hold rules when policy requires it.
6. **Retention and legal hold:**
   - Policy per desk, role and jurisdiction.
   - Holds suspend deletion.
   - Deletion at end of retention is itself logged in the ledger.
7. **Search and review:**
   - Full-text and phonetic search with filters (person, desk, counterparty, time, instrument).
   - Review audio and transcript side by side.
   - Reviewer access is logged.
8. **Surveillance hooks:**
   - Lexicon and rule hits, with carveout rule packs and lexcore citations for market-abuse indicators.
   - Export to the firm's existing e-comms surveillance tool.
   - voicegate flags; humans decide.
9. **Export:** eDiscovery and regulator-request bundles (audio, transcript, metadata, the ledger extract and the verification result).

### Beyond recording: voice analytics and gated voice agents
Recording and the ledger are the base. Built on them:
- **Voice analytics:**
  - Spotting vulnerable customers, as Consumer Duty and FCA FG21/1 describe.
  - Spotting complaints and expressions of dissatisfaction, routed into complaint handling under DISP 1.
  - Checks that required disclosures and risk warnings were read, using carveout rule packs with lexcore citations.
  - Every flag links to the audio and the transcript span behind it.
- **Gated voice agents (inbound and outbound):**
  - Speech-to-text, then an LLM through the firm's own model deployment (shared adapter with deskcore), then text-to-speech, all inside the tenancy.
  - The agent says it is an AI and that the call is recorded at the start of every call.
  - Its tool calls go through mpl, which checks them against contracts and asks closegate: allow-lists, human approval for anything that changes an account, the kill switch and access reviews.
  - Hand-off to a human is always available, and is forced on a vulnerability or complaint signal.
  - Agents never give regulated advice or execute transactions on their own.
- **Live assist:** real-time prompts to a human adviser or dealer during a call, such as a disclosure not yet given or a vulnerability cue. They are suggestions only, and every one is logged.
- **Rollout:** the shadowdesk ladder applies to agents. They start in shadow mode, transcribing and suggesting what they would say while a human handles the call, before any live use.

## 3. Deployment inside the firm's cloud

| Cloud | Compute | Immutable store | Keys | Identity |
|---|---|---|---|---|
| Azure | AKS or Container Apps; GPU node pool | Blob with immutability policy | Key Vault (firm-managed HSM optional) | Entra ID |
| AWS | EKS; GPU node group | S3 Object Lock (compliance mode) | KMS | IAM Identity Center or Entra via OIDC |
| GCP | GKE; GPU node pool | GCS bucket lock | Cloud KMS (CMEK) | Google Workspace or Entra via OIDC |

- One Terraform module per cloud, plus Bicep for Azure.
- A guided setup lists every resource and region it will create before anything is deployed, then verifies the deployment.
- Private networking only, with no public endpoints.
- Residency is set per region, and data never crosses regions unless policy allows it.
- Single-tenant by design: one deployment per firm, operated by the firm.

## 4. Where it fits in esploro-group (integration-first)
- **deskcore, adviserdesk and opsdesk:**
  - Recordings and transcripts feed meeting notes and suitability drafts in adviserdesk, and investigations and complaint files in opsdesk.
  - The desktop apps use Voicegate's search and review API under the same Entra sign-in.
- **mpl:** the runtime layer for voice agents' tool calls, with contracts, regulus checks, closegate gating, and regulog-format records that sit next to the call ledger.
- **regulus:** policy, purpose codes and redaction.
- **closegate:** approvals for sensitive actions (export, hold release, deletion overrides), with the kill switch and access reviews.
- **carveout and lexcore:** surveillance rule packs with citations.
- **regllm:** transcripts become evaluation and training data only with the firm's opt-in, and always after redaction.

## 5. What changes in this repo
- The README describes the in-tenancy recording system.
- The existing crates stay. New crates:
  - `voicegate-capture` (SIPREC, the Teams bot, upload);
  - `voicegate-ledger` (hash chain and verify);
  - `voicegate-retention` (policy, holds, deletion);
  - `voicegate-search`;
  - `voicegate-export`.
- Storage moves from "S3-first" to a cloud-neutral object-store trait with WORM backends for S3, Azure Blob and GCS.
- Auth moves from API keys to OIDC with roles: recorder admin, compliance reviewer, supervisor, auditor and user (own calls only). Service identities are used for the capture connectors.
- The SDKs stay for the transcription API. They connect to the firm's own deployment.

## 6. Phases

| Phase | Deliverable |
|---|---|
| 0 Design | ADRs: storage guarantees per cloud, ledger format, identity model, capture connectors; STRIDE threat model; a records-retention mapping template for compliance teams |
| 1 Core | Object-store trait with WORM backends; ledger and `verify`; upload capture; existing ASR pipeline on the new storage; Terraform for one cloud (Azure first) |
| 2 Capture | SIPREC connector; Teams compliance recording bot; retention and holds |
| 3 Review | Search, review UI (through deskcore), access logging, export bundles |
| 4 Surveillance and other clouds | Lexicon and rule hooks, AWS and GCP modules, US and Asia-Pacific retention presets |
| 5 Analytics | Vulnerability, complaint and disclosure checks with citations; live assist |
| 6 Voice agents | Gated inbound agent in shadow mode first, then assisted, with closegate tools and forced hand-off |

## 7. Open questions
- Which capture source comes first: Teams compliance recording or SIPREC?
- Which cloud should the first reference deployment use? Azure is assumed, to match deskcore.
- Should the REST endpoints that follow the Rev.ai job API shape be kept as an optional compatibility layer, or replaced by a voicegate-native API?
- Which text-to-speech and speech-to-text models should the voice agents use, given they must run in the tenancy (open weights versus a cloud-native in-region service)?
- Which voice-agent use case comes first: authenticated balance and status queries, appointment booking, or collections?
