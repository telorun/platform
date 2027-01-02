{{/* What the agent's pod, its configuration, its Role and its NetworkPolicy are named: the release's name, ending in
     `agent`. The bare release name is the install's identity, which every namespace the agent made holds on to: its
     account, `deploy.telo.run/install` and what is named `<release>-…` stay on it. */}}
{{- define "telo-agent.name" -}}
{{- .Release.Name }}{{ if not (regexMatch "(^|-)agent$" .Release.Name) }}-agent{{ end -}}
{{- end -}}

{{/* The relay's port: the Service's port and the agent's numbered targetPort. */}}
{{- define "telo-agent.relayPort" -}}8443{{- end -}}

{{/* The ports of the agent's pod its activator listens at, which its configuration names and its NetworkPolicy admits:
     no value, so that the two are always one. */}}
{{- define "telo-agent.activatorPortRange" -}}20000-29999{{- end -}}

{{/* The ones beside them that only the claimants of a need offering reach, which the agent admits them to by a
     NetworkPolicy per offering: what the confinement policy holds those to, and no value either. */}}
{{- define "telo-agent.claimantPortRange" -}}10000-19999{{- end -}}

{{/* A CEL test that the number expression `var` is in one of those two ranges. */}}
{{- define "telo-agent.activatorPort" -}}
{{- $parts := list -}}
{{- range $range := list (include "telo-agent.activatorPortRange" .root) (include "telo-agent.claimantPortRange" .root) -}}
{{- $ends := splitList "-" $range -}}
{{- $parts = append $parts (printf "(%s >= %s && %s <= %s)" $.var (first $ends) $.var (last $ends)) -}}
{{- end -}}
({{ join " || " $parts }})
{{- end -}}

{{/* Whether routes attach to a Gateway: no answer where `auto` is left to find the layer itself. */}}
{{- define "telo-agent.gatewayLayer" -}}
{{- if or (eq .Values.routing.mode "gateway") (and .Values.gateway.name (eq .Values.routing.mode "auto")) -}}true{{- end -}}
{{- end -}}

{{- define "telo-agent.readinessPort" -}}8090{{- end -}}

{{/* The labels without `app.kubernetes.io/name`, for an object that names itself: a repeated key is refused by Flux's post-render parse. */}}
{{- define "telo-agent.releaseLabels" -}}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "telo-agent.labels" -}}
app.kubernetes.io/name: telo-agent
{{ include "telo-agent.releaseLabels" . }}
{{- end -}}

{{- define "telo-agent.selector" -}}
app.kubernetes.io/name: telo-agent
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{/* The image as the chart wants it: by digest when one is given, else by tag. */}}
{{- define "telo-agent.chartImage" -}}
{{- if .Values.image.digest -}}
{{ .Values.image.repository }}@{{ .Values.image.digest }}
{{- else -}}
{{ .Values.image.repository }}:{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end -}}
{{- end -}}

{{/* The pod templates this upgrade takes over from, as JSON: the live Deployment's; where it is not there yet and an
     earlier chart's of the bare release name is, and runs a release newer than this chart's, its ReplicaSets scaled
     above 0: the one alone whether ready or not, or of several those with a ready pod. Its own template may be an
     update nothing proved yet, and the agent that would put it back is removed with it. The ReplicaSets are listed
     then alone: a lookup the deployer may not make fails the render. */}}
{{- define "telo-agent.liveTemplates" -}}
{{- $templates := list -}}
{{- $name := include "telo-agent.name" . -}}
{{- $live := lookup "apps/v1" "Deployment" .Release.Namespace $name -}}
{{- if $live -}}
{{- $templates = append $templates $live.spec.template -}}
{{- else if ne $name .Release.Name -}}
{{- $earlier := lookup "apps/v1" "Deployment" .Release.Namespace .Release.Name -}}
{{- if eq (dig "metadata" "labels" "app.kubernetes.io/name" "" $earlier) "telo-agent" -}}
{{- $release := dig "spec" "template" "metadata" "annotations" "deploy.telo.run/release" "" $earlier -}}
{{- if and $release (eq ((semver $release).Compare (semver .Chart.AppVersion)) 1) -}}
{{- $owned := list -}}
{{- range $set := (lookup "apps/v1" "ReplicaSet" .Release.Namespace "").items -}}
{{- range $owner := dig "metadata" "ownerReferences" list $set -}}
{{- if and (eq $owner.uid $earlier.metadata.uid) (gt (int (dig "spec" "replicas" 0 $set)) 0) -}}
{{- $owned = append $owned $set -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if eq (len $owned) 1 -}}
{{- $only := first $owned -}}
{{- $templates = append $templates $only.spec.template -}}
{{- else -}}
{{- range $set := $owned -}}
{{- if gt (int (dig "status" "readyReplicas" 0 $set)) 0 -}}
{{- $templates = append $templates $set.spec.template -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- toJson $templates -}}
{{- end -}}

{{/* The image and release the Deployment is given. A values-only upgrade never downgrades: where what runs has a
     `deploy.telo.run/release` newer than the chart's appVersion (the agent updated itself), its image and release
     are kept. */}}
{{- define "telo-agent.pin" -}}
{{- $image := include "telo-agent.chartImage" . -}}
{{- $release := .Chart.AppVersion -}}
{{- range $template := include "telo-agent.liveTemplates" . | fromJsonArray -}}
{{- $annotations := dig "metadata" "annotations" dict $template -}}
{{- $liveRelease := get $annotations "deploy.telo.run/release" -}}
{{- $liveImage := get $annotations "deploy.telo.run/image" -}}
{{- if and $liveRelease $liveImage -}}
{{- if eq ((semver $liveRelease).Compare (semver $release)) 1 -}}
{{- $image = $liveImage -}}
{{- $release = $liveRelease -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- dict "image" $image "release" $release | toJson -}}
{{- end -}}

{{- define "telo-agent.enrollmentSecret" -}}
{{- with .Values.enrollment.existingSecret -}}{{ tpl . $ }}{{- else -}}{{ printf "%s-enrollment" .Release.Name }}{{- end -}}
{{- end -}}

{{- define "telo-agent.enrollmentKey" -}}
{{- if .Values.enrollment.existingSecret -}}{{ .Values.enrollment.existingSecretKey }}{{- else -}}token{{- end -}}
{{- end -}}

{{/* The release namespace's Secrets the agent reads by name, as a JSON list. */}}
{{- define "telo-agent.readSecrets" -}}
{{- $names := list (include "telo-agent.enrollmentSecret" .) -}}
{{- range .Values.image.pullSecrets }}{{ $names = append $names . }}{{ end -}}
{{- range .Values.runtimeImage.pullSecrets }}{{ $names = append $names . }}{{ end -}}
{{- if .Values.routing.ingressTlsSecret }}{{ $names = append $names .Values.routing.ingressTlsSecret }}{{ end -}}
{{- $names | uniq | toJson -}}
{{- end -}}

{{/* A value as JSON, whole numbers as integers: Helm reads every number as a float, which prints 4.29e+09. */}}
{{- define "telo-agent.json" -}}
{{- if kindIs "map" . -}}
{{- $parts := list -}}
{{- range $key, $value := . -}}
{{- $parts = append $parts (printf "%s:%s" ($key | toJson) (include "telo-agent.json" $value)) -}}
{{- end -}}
{{- printf "{%s}" (join "," $parts) -}}
{{- else if kindIs "slice" . -}}
{{- $parts := list -}}
{{- range $value := . -}}
{{- $parts = append $parts (include "telo-agent.json" $value) -}}
{{- end -}}
{{- printf "[%s]" (join "," $parts) -}}
{{- else if kindIs "float64" . -}}
{{- printf "%d" (int64 .) -}}
{{- else -}}
{{- toJson . -}}
{{- end -}}
{{- end -}}

{{/* The entries of a map that are set. */}}
{{- define "telo-agent.compact" -}}
{{- $out := dict -}}
{{- range $key, $value := . -}}
{{- if not (empty $value) }}{{ $_ := set $out $key $value }}{{ end -}}
{{- end -}}
{{- toJson $out -}}
{{- end -}}

{{/* The agent's config.yaml (JSON is YAML): the `kubernetes` member, `update`, `limits`, `sessions` and
     `controlPlane`. */}}
{{- define "telo-agent.config" -}}
{{- $v := .Values -}}
{{- $kubernetes := dict "namespacePrefix" $v.namespacePrefix "stageNamespaces" true "install" .Release.Name "relayService" (printf "%s-relay" .Release.Name) "namespaceRole" (printf "%s-namespace" .Release.Name) "confinementPolicy" (printf "%s-confinement" .Release.Name) "activatorPortRange" (include "telo-agent.activatorPortRange" .) "claimantPortRange" (include "telo-agent.claimantPortRange" .) -}}
{{- $sections := dict
  "image" (dict "pullSecrets" $v.image.pullSecrets)
  "instances" (dict "architecture" $v.instances.architecture "nodeSelector" $v.instances.nodeSelector "tolerations" $v.instances.tolerations "runtimeClassName" $v.instances.runtimeClassName)
  "runtimeImage" (dict "repository" $v.runtimeImage.repository "pullSecrets" $v.runtimeImage.pullSecrets)
  "routing" (dict "mode" $v.routing.mode "ingressClassName" $v.routing.ingressClassName "ingressTlsSecret" $v.routing.ingressTlsSecret)
  "gateway" (dict "name" $v.gateway.name "namespace" $v.gateway.namespace "dataPlaneNamespaces" $v.gateway.dataPlaneNamespaces)
  "certificates" (dict "http01Issuer" $v.certificates.http01Issuer "dns01Issuer" $v.certificates.dns01Issuer "internalIssuer" $v.certificates.internalIssuer "external" $v.certificates.external)
  "storage" (dict "storageClass" $v.storage.storageClass)
  "closures" (dict "storageClass" $v.closures.storageClass "size" $v.closures.size "accessMode" $v.closures.accessMode)
  "network" (dict "egressExcept" $v.network.egressExcept) -}}
{{- range $name, $raw := $sections -}}
{{- $set := include "telo-agent.compact" $raw | fromJson -}}
{{- if $set }}{{ $_ := set $kubernetes $name $set }}{{ end -}}
{{- end -}}
{{- $config := dict "kubernetes" $kubernetes "update" $v.update -}}
{{- with $v.controlPlane.upstream }}{{ $_ := set $config "controlPlane" (dict "upstream" (tpl . $)) }}{{ end -}}
{{- if $v.limits }}{{ $_ := set $config "limits" $v.limits }}{{ end -}}
{{- if $v.sessions }}{{ $_ := set $config "sessions" $v.sessions }}{{ end -}}
{{- include "telo-agent.json" $config -}}
{{- end -}}

{{/* A CEL test that the string expression `var` is a namespace of the agent's grammar. */}}
{{- define "telo-agent.allowedNamespace" -}}
{{- $prefix := .root.Values.namespacePrefix -}}
({{ .var }} in [{{ range $index, $suffix := list "state" "closures" "edge" "check-a" "check-b" "check-c" }}{{ if $index }}, {{ end }}'{{ $prefix }}-{{ $suffix }}'{{ end }}] || {{ .var }}.startsWith('{{ $prefix }}-app-') || {{ .var }}.startsWith('{{ $prefix }}-stage-') || {{ .var }}.startsWith('{{ $prefix }}-session-'))
{{- end -}}

{{/* A CEL test that the namespace object `var` carries this install's label: the Helm release name. */}}
{{- define "telo-agent.installed" -}}
(has({{ .var }}.metadata.labels) && 'deploy.telo.run/install' in {{ .var }}.metadata.labels && {{ .var }}.metadata.labels['deploy.telo.run/install'] == '{{ .root.Release.Name }}')
{{- end -}}

{{/* A CEL test that field `field` of `new` and `old` is the same, absent in both or equal. */}}
{{- define "telo-agent.same" -}}
(has({{ .new }}.{{ .field }}) ? (has({{ .old }}.{{ .field }}) && {{ .new }}.{{ .field }} == {{ .old }}.{{ .field }}) : !has({{ .old }}.{{ .field }}))
{{- end -}}

{{/* Those tests for every field of a list, joined by `&&`. */}}
{{- define "telo-agent.sameAll" -}}
{{- $parts := list -}}
{{- range $field := .fields -}}
{{- $parts = append $parts (include "telo-agent.same" (dict "new" $.new "old" $.old "field" $field)) -}}
{{- end -}}
{{- join " && " $parts -}}
{{- end -}}
