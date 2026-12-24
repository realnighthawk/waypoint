{{/*
A tailnet sidecar: Tailscale's own image, joined under the chart's tags with an OAuth client's secret or the device's own key, in userspace mode (no NET_ADMIN, no TUN).
Inbound tailnet connections reach the app on localhost; the app reaches the tailnet through the sidecar's SOCKS5 port, 127.0.0.1:<socksPort>.
The node's identity is kept in the Secret <fullname>-tailnet, which only this pod's ServiceAccount may read or change, so a restart is the same
device. A native sidecar (an init container that keeps running): it is up before the app starts and stops after it.
*/}}
{{- define "waypoint.tailnetSidecar" -}}
{{- $t := .Values.tailnet -}}
- name: tailnet
  image: "{{ $t.image.repository }}:{{ $t.image.tag }}"
  imagePullPolicy: IfNotPresent
  restartPolicy: Always
  env:
    {{- $kind := $t.authKey.kind | default "oauth" }}
    {{- if eq $kind "oauth" }}
    # Not TS_CLIENT_SECRET: containerboot reads that name itself, and refuses it beside TS_AUTHKEY.
    - name: OAUTH_CLIENT_SECRET
      valueFrom:
        secretKeyRef:
          name: {{ required "tailnet.authKey.existingSecret.name is required with tailnet.enabled" $t.authKey.existingSecret.name }}
          key: {{ $t.authKey.existingSecret.key }}
    # An OAuth client's secret joins as a tagged, pre-approved device that outlives the pod.
    - name: TS_AUTHKEY
      value: "$(OAUTH_CLIENT_SECRET)?ephemeral=false&preauthorized=true"
    {{- else if eq $kind "key" }}
    # The device's own one-time key, minted for it with its tags: used once, on the first start (the node is kept in TS_KUBE_SECRET).
    - name: TS_AUTHKEY
      valueFrom:
        secretKeyRef:
          name: {{ required "tailnet.authKey.existingSecret.name is required with tailnet.enabled" $t.authKey.existingSecret.name }}
          key: {{ $t.authKey.existingSecret.key }}
    {{- else }}
    {{- fail "tailnet.authKey.kind must be oauth or key" }}
    {{- end }}
    - name: TS_EXTRA_ARGS
      value: "--advertise-tags={{ tpl (join "," (required "tailnet.tags is required with tailnet.enabled" $t.tags)) . }}"
    - name: TS_HOSTNAME
      value: {{ tpl ($t.hostname | default (include "waypoint.fullname" .)) . | quote }}
    - name: TS_KUBE_SECRET
      value: {{ include "waypoint.fullname" . }}-tailnet
    - name: TS_USERSPACE
      value: "true"
    - name: TS_SOCKS5_SERVER
      value: "127.0.0.1:{{ $t.socksPort }}"
    - name: TS_SOCKET
      value: /run/tailnet/tailscaled.sock
    - name: TS_AUTH_ONCE
      value: "true"
    - name: POD_NAME
      valueFrom: { fieldRef: { fieldPath: metadata.name } }
    - name: POD_UID
      valueFrom: { fieldRef: { fieldPath: metadata.uid } }
  securityContext:
    allowPrivilegeEscalation: false
    readOnlyRootFilesystem: true
    capabilities:
      drop: [ALL]
  resources:
    requests: { cpu: 10m, memory: 32Mi }
    limits: { memory: 128Mi }
  volumeMounts:
    - name: tailnet-tmp
      mountPath: /tmp
    # Its local API, on a volume of its own so the app can be given that and nothing else.
    - name: tailnet-socket
      mountPath: /run/tailnet
    # The pod mounts no ServiceAccount token; only this container gets one, to keep its state Secret.
    - name: tailnet-token
      mountPath: /var/run/secrets/kubernetes.io/serviceaccount
      readOnly: true
{{- end -}}

{{- define "waypoint.tailnetVolumes" -}}
- name: tailnet-tmp
  emptyDir: {}
- name: tailnet-socket
  emptyDir: {}
- name: tailnet-token
  projected:
    sources:
      - serviceAccountToken:
          path: token
          expirationSeconds: 3600
      - configMap:
          name: kube-root-ca.crt
          items: [{ key: ca.crt, path: ca.crt }]
      - downwardAPI:
          items: [{ path: namespace, fieldRef: { fieldPath: metadata.namespace } }]
{{- end -}}

{{/* The state Secret, made empty (the sidecar fills it; an upgrade leaves what it wrote), and leave for the sidecar to keep only that one Secret. */}}
{{- define "waypoint.tailnetAccess" -}}
{{- $name := printf "%s-tailnet" (include "waypoint.fullname" .) -}}
apiVersion: v1
kind: Secret
metadata:
  name: {{ $name }}
  labels:
    {{- include "waypoint.labels" . | nindent 4 }}
  annotations:
    helm.sh/resource-policy: keep
type: Opaque
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: {{ $name }}
  labels:
    {{- include "waypoint.labels" . | nindent 4 }}
rules:
  - apiGroups: [""]
    resources: [secrets]
    resourceNames: [{{ $name }}]
    verbs: [get, update, patch]
  - apiGroups: [""]
    resources: [events]
    verbs: [create, patch]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata:
  name: {{ $name }}
  labels:
    {{- include "waypoint.labels" . | nindent 4 }}
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: Role
  name: {{ $name }}
subjects:
  - kind: ServiceAccount
    name: {{ include "waypoint.fullname" . }}
{{- end -}}
