{{- define "telo-control-plane.name" -}}{{ .Release.Name }}-control-plane{{- end -}}

{{- define "telo-control-plane.labels" -}}
app.kubernetes.io/name: telo-control-plane
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "telo-control-plane.selector" -}}
app.kubernetes.io/name: telo-control-plane
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{/* The host the control plane answers at: controlPlane.host, else telo.<baseDomain>. */}}
{{- define "telo-control-plane.host" -}}
{{- .Values.controlPlane.host | default (and .Values.baseDomain (printf "telo.%s" .Values.baseDomain)) -}}
{{- end -}}

{{- define "telo-control-plane.address" -}}https://{{ include "telo-control-plane.host" . }}{{- end -}}

{{/* Studio's own address where it is served at another host; empty otherwise. */}}
{{- define "telo-control-plane.studioUrl" -}}
{{- with .Values.studio.host }}https://{{ . }}{{ end -}}
{{- end -}}

{{/* The values of `database.cnpg` and every other key newer than an installed release are read through a default:
     `helm upgrade --reuse-values` brings the old chart's values alone. */}}
{{- define "telo-control-plane.cnpg" -}}{{ (.Values.database.cnpg | default dict).enabled | default "" }}{{- end -}}

{{/* The CloudNativePG Cluster; never the chart's own name, which the operator would give its service account. */}}
{{- define "telo-control-plane.databaseCluster" -}}{{ include "telo-control-plane.name" . }}-db{{- end -}}

{{/* The Secret and its key holding the store's URL, as JSON; `{}` for SQLite. The operator makes that of its Cluster. */}}
{{- define "telo-control-plane.databaseUrl" -}}
{{- if include "telo-control-plane.cnpg" . -}}
{{- dict "name" (printf "%s-app" (include "telo-control-plane.databaseCluster" .)) "key" "uri" | toJson -}}
{{- else if .Values.database.existingSecret -}}
{{- dict "name" .Values.database.existingSecret "key" .Values.database.existingSecretKey | toJson -}}
{{- else -}}{}{{- end -}}
{{- end -}}

{{/* As `databaseUrl`, of the authorities the database's certificate is held to; `{}` for the public ones. */}}
{{- define "telo-control-plane.databaseCa" -}}
{{- if include "telo-control-plane.cnpg" . -}}
{{- dict "name" (printf "%s-ca" (include "telo-control-plane.databaseCluster" .)) "key" "ca.crt" | toJson -}}
{{- else if .Values.database.existingCaSecret -}}
{{- dict "name" .Values.database.existingCaSecret "key" (.Values.database.existingCaSecretKey | default "ca.crt") | toJson -}}
{{- else -}}{}{{- end -}}
{{- end -}}

{{- define "telo-control-plane.databaseCaDir" -}}/etc/telo-control-plane-database{{- end -}}

{{/* "true" where the store is a PostgreSQL. */}}
{{- define "telo-control-plane.postgres" -}}
{{- if or (include "telo-control-plane.cnpg" .) .Values.database.existingSecret }}true{{ end -}}
{{- end -}}

{{/* "true" where the chart keeps the encryption key, in the Secret the init container `encryption-key` fills. */}}
{{- define "telo-control-plane.keepsKey" -}}
{{- if and (include "telo-control-plane.postgres" .) (not .Values.encryptionKey.existingSecret) }}true{{ end -}}
{{- end -}}

{{- define "telo-control-plane.keySecret" -}}{{ include "telo-control-plane.name" . }}-encryption-key{{- end -}}

{{/* What holds data, kept by `helm uninstall` and by Argo CD, which takes the first as no ban on pruning. */}}
{{- define "telo-control-plane.kept" -}}
helm.sh/resource-policy: keep
argocd.argoproj.io/sync-options: Prune=false,Delete=false
{{- end -}}

{{/* "true" while anything is kept in files of the state directory: the store, blobs or backups. */}}
{{- define "telo-control-plane.fileBacked" -}}
{{- $s3 := and (hasPrefix "s3://" .Values.blobs.url) (hasPrefix "s3://" .Values.backups.url) -}}
{{- if or (not (include "telo-control-plane.postgres" .)) (not $s3) }}true{{ end -}}
{{- end -}}

{{- define "telo-control-plane.image" -}}
{{- if .Values.image.digest -}}
{{ .Values.image.repository }}@{{ .Values.image.digest }}
{{- else -}}
{{ .Values.image.repository }}:{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end -}}
{{- end -}}

{{/* The agent's image, which the containers `enrollment` and `encryption-key` run: the agent of this release. */}}
{{- define "telo-control-plane.agentImage" -}}
{{- $image := .Values.agent.image | default dict -}}
{{- $repository := $image.repository | default "docker.io/telorun/telo-agent" -}}
{{- if $image.digest -}}
{{ $repository }}@{{ $image.digest }}
{{- else -}}
{{ $repository }}:{{ $image.tag | default .Chart.AppVersion }}
{{- end -}}
{{- end -}}

{{- define "telo-control-plane.enrollmentSecret" -}}{{ .Release.Name }}-enrollment{{- end -}}

{{- define "telo-control-plane.stateDir" -}}/var/lib/telo-control-plane{{- end -}}

{{/* The settings `serve` and `relay` share, as env entries; `.root` is the chart's context. The relay opens the store
     and its backups, never the blobs, so it is given no blob location. */}}
{{- define "telo-control-plane.settings" -}}
{{- $values := .root.Values -}}
{{- with include "telo-control-plane.databaseUrl" .root | fromJson }}
- name: TELO_CONTROL_PLANE_DATABASE_URL
  valueFrom:
    secretKeyRef: { name: {{ .name }}, key: {{ .key }} }
{{- end }}
{{- with include "telo-control-plane.databaseCa" .root | fromJson }}
- { name: TELO_CONTROL_PLANE_DATABASE_CA_FILE, value: {{ include "telo-control-plane.databaseCaDir" $.root }}/ca.crt }
{{- end }}
{{- with $values.encryptionKey.existingSecret }}
- name: TELO_CONTROL_PLANE_ENCRYPTION_KEY
  valueFrom:
    secretKeyRef: { name: {{ . }}, key: {{ $values.encryptionKey.existingSecretKey }} }
{{- end }}
{{- if include "telo-control-plane.keepsKey" .root }}
- name: TELO_CONTROL_PLANE_ENCRYPTION_KEY
  valueFrom:
    secretKeyRef: { name: {{ include "telo-control-plane.keySecret" .root }}, key: key }
{{- end }}
{{- if not .relay }}
{{- with $values.name }}
- { name: TELO_CONTROL_PLANE_NAME, value: {{ . | quote }} }
{{- end }}
{{- with $values.blobs.url }}
- { name: TELO_CONTROL_PLANE_BLOB_URL, value: {{ . | quote }} }
{{- end }}
{{- end }}
{{- with $values.backups.url }}
- { name: TELO_CONTROL_PLANE_BACKUP_URL, value: {{ . | quote }} }
{{- end }}
{{- with $values.trustedProxies }}
- { name: TELO_CONTROL_PLANE_TRUSTED_PROXIES, value: {{ join "," . | quote }} }
{{- end }}
{{- with $values.sessions.maxPerOwner }}
- { name: TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.sessions.maxKeptPerOwner }}
- { name: TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.sessions.maxRunningSeconds }}
- { name: TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.sessions.retentionSeconds }}
- { name: TELO_CONTROL_PLANE_SESSION_RETENTION_SECONDS, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.shares.maxConnectedPerOwner }}
- { name: TELO_CONTROL_PLANE_MAX_CONNECTED_SHARES_PER_OWNER, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.shares.maxBytesPerSecond }}
- { name: TELO_CONTROL_PLANE_MAX_SHARE_BYTES_PER_SECOND, value: {{ . | int64 | quote }} }
{{- end }}
{{- with $values.packageUpstream }}
- { name: TELO_CONTROL_PLANE_PACKAGE_UPSTREAM, value: {{ . | quote }} }
{{- end }}
{{- end -}}

{{/* What `serve` and `relay` take whole from Secrets. The blobs' credentials are for the blobs alone and the
     backups' for the backups alone. The relay opens the backups, never the blobs, and is given none of the session
     agent's secrets. */}}
{{- define "telo-control-plane.envFrom" -}}
{{- $values := .root.Values -}}
{{- $blobs := and (not .relay) $values.blobs.existingSecret -}}
{{- $backups := $values.backups.existingSecret -}}
{{- $agent := and (not .relay) $values.sessionAgent.existingSecret -}}
{{- if or $blobs $backups $agent }}
envFrom:
  {{- with $blobs }}
  - secretRef: { name: {{ . }} }
  {{- end }}
  {{- with $backups }}
  - prefix: TELO_CONTROL_PLANE_BACKUP_
    secretRef: { name: {{ . }} }
  {{- end }}
  {{- with $agent }}
  - prefix: TELO_CONTROL_PLANE_SESSION_AGENT_SECRET_
    secretRef: { name: {{ . }} }
  {{- end }}
{{- end }}
{{- end -}}

{{/* What the agent's image runs as beside the control plane: the container `enrollment` and the init container
     `encryption-key`, which alone are given the account's token. */}}
{{- define "telo-control-plane.agentCommand" -}}
image: {{ include "telo-control-plane.agentImage" . | quote }}
imagePullPolicy: {{ ((.Values.agent.image | default dict).pullPolicy) | default "IfNotPresent" }}
securityContext:
  allowPrivilegeEscalation: false
  readOnlyRootFilesystem: true
  capabilities:
    drop: [ALL]
resources:
  requests: { cpu: 5m, memory: 16Mi }
  limits: { memory: 64Mi }
volumeMounts:
  - { name: state, mountPath: {{ include "telo-control-plane.stateDir" . }}, readOnly: true }
  - { name: account, mountPath: /var/run/secrets/kubernetes.io/serviceaccount, readOnly: true }
{{- end -}}

{{/* How the control plane's hosts are routed, as JSON: the top-level routing, gateway and certificates where any of
     them is set, else the agent's. `layer` is gateway, ingress or none, and empty where nothing says; `at` is the
     prefix of the values it was read from. */}}
{{- define "telo-control-plane.routing" -}}
{{- $at := "" -}}
{{- $read := dict -}}
{{- $set := false -}}
{{- range $section := list "routing" "gateway" "certificates" -}}
{{- $values := index $.Values $section | default dict -}}
{{- $_ := set $read $section $values -}}
{{- range $value := $values }}{{ if $value }}{{ $set = true }}{{ end }}{{ end -}}
{{- end -}}
{{- if and (not $set) .Values.agent.enabled -}}
{{- $at = "agent." -}}
{{- range $section := keys $read }}{{ $_ := set $read $section (index $.Values.agent $section | default dict) }}{{ end -}}
{{- end -}}
{{- $class := $read.routing.ingressClassName | default "" -}}
{{- $layer := $read.routing.mode | default "auto" -}}
{{- if eq $layer "auto" -}}
{{- $layer = "" -}}
{{- if $read.gateway.name -}}
{{- $layer = "gateway" -}}
{{- else if $class -}}
{{- $layer = "ingress" -}}
{{- else if .Values.agent.enabled -}}
{{- /* The one class of the cluster, where it is not the default: as the agent finds it. */ -}}
{{- $layer = "ingress" -}}
{{- $classes := (lookup "networking.k8s.io/v1" "IngressClass" "" "").items | default list -}}
{{- if eq (len $classes) 1 -}}
{{- $only := first $classes -}}
{{- if ne (dig "metadata" "annotations" "ingressclass.kubernetes.io/is-default-class" "" $only) "true" }}{{ $class = $only.metadata.name }}{{ end -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- dict "at" $at "layer" $layer "class" $class "tlsSecret" ($read.routing.ingressTlsSecret | default "") "gateway" $read.gateway "certificates" $read.certificates | toJson -}}
{{- end -}}

{{/* The names no public authority vouches for, which are the agent's and the control plane's own
     (`is_publicly_certifiable`): scripts/chart-e2e.mjs holds them to be. */}}
{{- define "telo-control-plane.privateNames" -}}localhost local internal lan home corp intranet home.arpa test example invalid{{- end -}}

{{/* Where the certificate of `.host` comes from on Ingress, of `.routing`, as JSON: `issuer`, or `secret`, or neither
     where the controller holds it, or `refused`, what to set. The rules of an environment's host, and its Secret's
     name, which an earlier agent's Ingress had, so that nothing is issued again. */}}
{{- define "telo-control-plane.certificate" -}}
{{- $routing := .routing -}}
{{- $certificates := $routing.certificates -}}
{{- $named := regexMatch (printf "(^|[.])(%s)$" (include "telo-control-plane.privateNames" .root | replace "." "[.]" | replace " " "|")) .host -}}
{{- $public := and (contains "." .host) (not $named) -}}
{{- $below := and (contains "." .host) (eq (regexReplaceAll "^[^.]+[.]" .host "") .root.Values.baseDomain) -}}
{{- $issuer := "" -}}
{{- $secret := "" -}}
{{- $refused := "" -}}
{{- if or $certificates.external (and $routing.tlsSecret (or $below (not $routing.at))) -}}
{{- $secret = $routing.tlsSecret -}}
{{- else -}}
{{- $issuers := ternary (list "http01Issuer" "dns01Issuer") (list "internalIssuer") $public -}}
{{- range $name := reverse $issuers }}{{ $issuer = get $certificates $name | default $issuer }}{{ end -}}
{{- if $issuer -}}
{{- $secret = printf "tls-%s" (sha256sum .host | trunc 12) -}}
{{- else -}}
{{- $names := list -}}
{{- range $name := $issuers }}{{ $names = append $names (printf "%scertificates.%s" $routing.at $name) }}{{ end -}}
{{- $refused = printf "%s is routed on Ingress and has no certificate: set %s, %srouting.ingressTlsSecret%s or %scertificates.external=true; or routing.mode=none where you route it yourself." .host (join " or " $names) $routing.at (ternary " (for a host one label below baseDomain)" "" (ne $routing.at "")) $routing.at -}}
{{- end -}}
{{- end -}}
{{- dict "issuer" $issuer "secret" $secret "refused" $refused | toJson -}}
{{- end -}}
