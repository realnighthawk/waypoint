{{/*
The workload every Waypoint service runs as: one Deployment, its ServiceAccount, and optionally a Service, a NetworkPolicy and a tailnet
sidecar (waypoint.tailnet*).
Called with a dict:
  root      the chart's context
  port      the container's HTTP port
  env       the chart's own env entries (a YAML list, rendered)
  replicas  pod count; Tower pins it to 1
  strategy  the Deployment strategy (default RollingUpdate)
  data      true for a volume of its own at /data, claimed by the chart as its full name
  peers     true to give the app the tailnet sidecar's local API at /run/tailnet, to identify its peers
  rollOn    rendered config whose change should restart the pods (optional): the release's own Secrets
*/}}
{{- define "waypoint.workload" -}}
{{- $root := .root -}}
{{- $v := $root.Values -}}

apiVersion: v1
kind: ServiceAccount
metadata:
  name: {{ include "waypoint.fullname" $root }}
  labels:
    {{- include "waypoint.labels" $root | nindent 4 }}
automountServiceAccountToken: false
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: {{ include "waypoint.fullname" $root }}
  labels:
    {{- include "waypoint.labels" $root | nindent 4 }}
spec:
  replicas: {{ .replicas | default 1 }}
  revisionHistoryLimit: 3
  strategy:
    type: {{ .strategy | default "RollingUpdate" }}
  selector:
    matchLabels:
      {{- include "waypoint.selectorLabels" $root | nindent 6 }}
  template:
    metadata:
      labels:
        {{- include "waypoint.selectorLabels" $root | nindent 8 }}
        app.kubernetes.io/component: {{ $root.Chart.Name }}
        app.kubernetes.io/part-of: waypoint
        {{- with $v.podLabels }}
        {{- toYaml . | nindent 8 }}
        {{- end }}
      {{- $annotations := $v.podAnnotations | default dict }}
      {{- with .rollOn }}
      {{- $annotations = merge (dict "checksum/config" (sha256sum .)) $annotations }}
      {{- end }}
      {{- with $annotations }}
      annotations:
        {{- toYaml . | nindent 8 }}
      {{- end }}
    spec:
      serviceAccountName: {{ include "waypoint.fullname" $root }}
      automountServiceAccountToken: false
      {{- with $v.imagePullSecrets }}
      imagePullSecrets:
        {{- toYaml . | nindent 8 }}
      {{- end }}
      {{- if ($v.tailnet).enabled }}
      initContainers:
        {{- include "waypoint.tailnetSidecar" $root | nindent 8 }}
      {{- end }}
      securityContext:
        # distroless's nonroot user; the image names it, which the kubelet cannot check against runAsNonRoot.
        runAsNonRoot: true
        runAsUser: 65532
        runAsGroup: 65532
        {{- if .data }}
        fsGroup: 65532
        {{- end }}
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: {{ $root.Chart.Name }}
          image: {{ include "waypoint.image" $root }}
          imagePullPolicy: {{ $v.image.pullPolicy | default "IfNotPresent" }}
          ports:
            - name: http
              containerPort: {{ .port }}
          env:
            {{- .env | nindent 12 }}
            {{- range $name, $value := $v.extraEnv }}
            - name: {{ $name }}
              value: {{ $value | quote }}
            {{- end }}
          {{- with $v.extraEnvFrom }}
          envFrom:
            {{- toYaml . | nindent 12 }}
          {{- end }}
          readinessProbe:
            httpGet: { path: /healthz, port: http }
            periodSeconds: 5
          livenessProbe:
            httpGet: { path: /healthz, port: http }
            periodSeconds: 15
            failureThreshold: 4
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: [ALL]
          {{- with $v.resources }}
          resources:
            {{- toYaml . | nindent 12 }}
          {{- end }}
          {{- $mounts := $v.extraVolumeMounts | default list }}
          {{- if .data }}
          {{- $mounts = append $mounts (dict "name" "data" "mountPath" "/data") }}
          {{- end }}
          {{- if and .peers ($v.tailnet).enabled }}
          {{- $mounts = append $mounts (dict "name" "tailnet-socket" "mountPath" "/run/tailnet" "readOnly" true) }}
          {{- end }}
          {{- with $mounts }}
          volumeMounts:
            {{- toYaml . | nindent 12 }}
          {{- end }}
        {{- with $v.extraContainers }}
        {{- tpl (toYaml .) $root | nindent 8 }}
        {{- end }}
      {{- $volumes := $v.extraVolumes | default list }}
      {{- if .data }}
      {{- $volumes = append $volumes (dict "name" "data" "persistentVolumeClaim" (dict "claimName" (include "waypoint.fullname" $root))) }}
      {{- end }}
      {{- if ($v.tailnet).enabled }}
      {{- $volumes = concat $volumes (fromYamlArray (include "waypoint.tailnetVolumes" $root)) }}
      {{- end }}
      {{- with $volumes }}
      volumes:
        {{- toYaml . | nindent 8 }}
      {{- end }}
      {{- with $v.nodeSelector }}
      nodeSelector:
        {{- toYaml . | nindent 8 }}
      {{- end }}
      {{- with $v.tolerations }}
      tolerations:
        {{- toYaml . | nindent 8 }}
      {{- end }}
      {{- with $v.affinity }}
      affinity:
        {{- toYaml . | nindent 8 }}
      {{- end }}
{{- if ($v.tailnet).enabled }}
---
{{ include "waypoint.tailnetAccess" $root }}
{{- end }}
{{- if ($v.service).enabled }}
---
apiVersion: v1
kind: Service
metadata:
  name: {{ include "waypoint.fullname" $root }}
  labels:
    {{- include "waypoint.labels" $root | nindent 4 }}
spec:
  type: {{ $v.service.type | default "ClusterIP" }}
  selector:
    {{- include "waypoint.selectorLabels" $root | nindent 4 }}
  ports:
    - name: http
      port: {{ $v.service.port | default .port }}
      targetPort: http
{{- end }}
{{- if ($v.networkPolicy).enabled }}
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: {{ include "waypoint.fullname" $root }}
  labels:
    {{- include "waypoint.labels" $root | nindent 4 }}
spec:
  podSelector:
    matchLabels:
      {{- include "waypoint.selectorLabels" $root | nindent 6 }}
  policyTypes: [Ingress]
  ingress:
    {{- toYaml ($v.networkPolicy.ingress | default list) | nindent 4 }}
{{- end }}
{{- end -}}

{{/*
The release's own Secret for a database URL, unless the values name an existing one. Called with the chart's context.
*/}}
{{- define "waypoint.databaseSecret" -}}
{{- if not ((.Values.database).existingSecret).name }}
apiVersion: v1
kind: Secret
metadata:
  name: {{ include "waypoint.fullname" . }}-database
  labels:
    {{- include "waypoint.labels" . | nindent 4 }}
type: Opaque
stringData:
  database-url: {{ required "database.url (or database.existingSecret.name) is required" .Values.database.url | quote }}
{{- end }}
{{- end -}}

{{- define "waypoint.databaseEnv" -}}
{{- include "waypoint.secretEnv" (dict "env" .env "ref" .root.Values.database.existingSecret "fallback" (dict "name" (printf "%s-database" (include "waypoint.fullname" .root)) "key" "database-url")) -}}
{{- end -}}
