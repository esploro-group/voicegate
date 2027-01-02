# voicegate on AWS, Azure and GCP

voicegate is meant to run inside a firm's own cloud account, so that
recordings, transcripts, models and keys stay there. This page says what you
can run on each cloud today and what is still planned. The plan itself is in
[`docs/PLAN.md`](../PLAN.md), section 3.

## What works today, on every cloud

The same three containers (api, control, worker) and Redis run on any
Kubernetes cluster, using the manifests in `deploy/k8s` and the steps in
[kubernetes.md](kubernetes.md):

- Build the images yourself and push them to the firm's own registry.
- Run them on the firm's EKS, AKS or GKE cluster, in the firm's network.
- Transcription runs in the worker pods with tinyasr on CPU, so no audio goes
  to an outside API. The only outbound call is the one-off model download from
  Hugging Face, which you can replace with a mirror (see kubernetes.md).
- Object storage goes through the AWS SDK for Rust, so voicegate talks to
  S3 or to any S3-compatible endpoint. Credentials come from the standard AWS
  SDK sources: environment variables from a Secret, or a workload identity on
  EKS.
  The worker writes job metadata with `If-Match`, so that two workers cannot
  overwrite each other's results. S3 supports this; check that your
  S3-compatible store does too (see `docs/integrations/regulus.md`).
- Redis can be the in-cluster `redis.yaml` or a managed Redis in the same
  account.

What does not exist in the code yet, on any cloud:

- Native Azure Blob Storage or Google Cloud Storage clients. Storage is S3 API
  only today.
- WORM storage settings (S3 Object Lock, Azure immutability policies, GCS
  bucket lock) and per-object encryption with a firm key. voicegate does not
  set any of these on the objects it writes. You can still turn on bucket-level
  defaults yourself, as described below.
- The hash-chained ledger and `voicegate verify`.
- Terraform or Bicep modules.

Also read the code-level gaps in [local.md](local.md#known-gaps); they apply
on every cloud.

## AWS

Works today:

- **Compute:** EKS with a CPU node group for the worker pods.
- **Storage:** an S3 bucket in the firm's account, set in
  `VOICEGATE_S3_BUCKET` and `AWS_REGION`. Leave `AWS_ENDPOINT_URL_S3` unset.
- **Credentials:** IAM Roles for Service Accounts or EKS Pod Identity, so no
  keys sit in the Secret. Give the role `s3:GetObject`, `s3:PutObject`,
  `s3:DeleteObject` and `s3:ListBucket` on that bucket only.
- **Encryption and retention, set on the bucket by you:** default encryption
  with an SSE-KMS key the firm manages, and, if you need it, S3 Object Lock
  with a default retention period. voicegate does not read or change these
  settings; the bucket applies them.
- **Images:** ECR in the same account.
- **Redis:** the in-cluster Redis, or ElastiCache.

Planned (PLAN.md): S3 Object Lock in compliance mode set by voicegate itself,
per-object KMS keys, a GPU node group for the Whisper engine, sign-in through
IAM Identity Center or Entra via OIDC, and a Terraform module.

## Azure

Works today:

- **Compute:** AKS with a CPU node pool for the worker pods.
- **Images:** ACR in the firm's subscription.
- **Redis:** the in-cluster Redis, or Azure Cache for Redis.
- **Storage:** Azure Blob Storage does not speak the S3 API, and voicegate has
  no Blob client yet. To use the firm's storage account today, put an
  S3-compatible gateway in front of it inside the cluster. One option is the
  [Versity S3 Gateway](https://github.com/versity/versitygw) (Apache-2.0, also
  used by the local stack) with its `azure` backend. Point
  `AWS_ENDPOINT_URL_S3` at the gateway's Service. We have not tested this
  set-up end to end.
- **Encryption and retention, set on the storage account by you:** encryption
  with a customer-managed key in Key Vault, and an immutability policy on the
  container if you need one.

Planned (PLAN.md): a native Blob backend with immutability policies,
Key Vault keys (with an HSM option), Entra ID sign-in, Container Apps as an
alternative to AKS, a GPU node pool, and Terraform plus Bicep. Azure is the
assumed first reference deployment.

## GCP

Works today:

- **Compute:** GKE with a CPU node pool for the worker pods.
- **Images:** Artifact Registry in the firm's project.
- **Redis:** the in-cluster Redis, or Memorystore for Redis.
- **Storage:** Cloud Storage has an S3-compatible XML API that accepts HMAC
  keys. Set `AWS_ENDPOINT_URL_S3=https://storage.googleapis.com`, put the HMAC
  access ID and secret in the Secret as `AWS_ACCESS_KEY_ID` and
  `AWS_SECRET_ACCESS_KEY`, and use the bucket name as usual. This relies on
  Google's S3 compatibility, which does not cover every S3 feature; we have
  not tested it end to end.
- **Encryption and retention, set on the bucket by you:** a default Cloud KMS
  key (CMEK) and, if you need it, a retention policy with bucket lock.

Planned (PLAN.md): a native GCS backend with bucket lock, Cloud KMS per
object, sign-in through Google Workspace or Entra via OIDC, a GPU node pool,
and a Terraform module.

## Across clouds, planned

From PLAN.md: a cloud-neutral object-store trait with WORM backends for S3,
Azure Blob and GCS; private networking with no public endpoints; residency set
per region; one single-tenant deployment per firm, run by the firm; and a
guided set-up that lists every resource and region before it deploys anything
and checks the deployment afterwards.
