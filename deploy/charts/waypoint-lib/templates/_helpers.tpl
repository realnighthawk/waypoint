{{/*
Names, labels and the image, for every Waypoint chart. Optional values a chart leaves out are simply not rendered, so each chart's
values.yaml lists only what it needs.
*/}}

{{- define "waypoint.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "waypoint.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- tpl .Values.fullnameOverride . | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "waypoint.selectorLabels" -}}
app.kubernetes.io/name: {{ include "waypoint.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "waypoint.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{ include "waypoint.selectorLabels" . }}
app.kubernetes.io/version: {{ include "waypoint.tag" . | quote }}
app.kubernetes.io/component: {{ .Chart.Name }}
app.kubernetes.io/part-of: waypoint
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{/* The image tag: the release's own, else the chart's appVersion. */}}
{{- define "waypoint.tag" -}}
{{- .Values.image.tag | default .Chart.AppVersion -}}
{{- end -}}

{{- define "waypoint.image" -}}
{{- printf "%s:%s" .Values.image.repository (include "waypoint.tag" .) -}}
{{- end -}}

{{/* An env entry read from a Secret: the one the values name, else this release's own (`fallback`). */}}
{{- define "waypoint.secretEnv" -}}
{{- $ref := .ref | default dict -}}
- name: {{ .env }}
  valueFrom:
    secretKeyRef:
      name: {{ $ref.name | default .fallback.name }}
      key: {{ $ref.key | default .fallback.key }}
{{- end -}}
