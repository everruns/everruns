{{- define "agentd.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "agentd.selector" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "agentd.labels" -}}
{{ include "agentd.selector" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{- end -}}

{{- define "agentd.keysSecret" -}}
{{- .Values.apiKeys.existingSecret | default (printf "%s-api-keys" (include "agentd.fullname" .)) -}}
{{- end -}}

{{- /* envFrom: the object store's Secret, then the user's own. */}}
{{- define "agentd.envFrom" -}}
{{- $from := list }}
{{- with .Values.storeEnvSecret }}
{{- $from = append $from (dict "secretRef" (dict "name" .)) }}
{{- end }}
{{- $from = concat $from .Values.envFrom }}
{{- if $from }}
envFrom:
{{- toYaml $from | nindent 2 }}
{{- end }}
{{- end -}}

{{- define "agentd.dpKeySecret" -}}
{{- .Values.dpKey.existingSecret -}}
{{- end -}}

{{- /* Environment every container of an HA install has. */}}
{{- define "agentd.haEnv" -}}
- { name: AGENTD_TOPOLOGY, value: /etc/agentd/topology/topology.json }
- { name: AGENTD_STORE, value: {{ .Values.store | quote }} }
- { name: AGENTD_INSTALL, value: "true" }
- { name: AGENTD_DATA_PLANE, value: agentd }
- name: AGENTD_DP_KEY
  valueFrom: { secretKeyRef: { name: {{ .Values.dpKey.existingSecret }}, key: dp-key } }
- name: AGENTD_DP_TOKEN
  valueFrom: { secretKeyRef: { name: {{ .Values.dpKey.existingSecret }}, key: link-token } }
- { name: RUST_LOG, value: "info,openraft=warn" }
{{- if .Values.envSecrets }}
- { name: AGENTD_ENV_SECRETS, value: "true" }
{{- end }}
{{- with .Values.env }}
{{ toYaml . }}
{{- end }}
{{- end -}}
