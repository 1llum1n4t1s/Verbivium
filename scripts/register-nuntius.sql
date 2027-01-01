INSERT INTO apps (
  app_id, display_name,
  license_app_slug, license_key_prefix, license_public_key,
  allowed_origins, model_allowlist,
  monthly_request_limit, monthly_token_limit, rpm_limit, max_output_tokens,
  enabled, created_at,
  auth_mode, service_key_hash, allow_images, max_request_bytes
) VALUES (
  'verbivium', 'Verbivium',
  '', '', '',
  '', 'haiku',
  1000, 12000000, 30, 8000,
  1, unixepoch(),
  'service', '0_U8d3RMDFq47LD3FwK8H96PrwzUuKZ6J18ybVc4Hs8', 0, 65536
)
ON CONFLICT(app_id) DO UPDATE SET
  model_allowlist = excluded.model_allowlist,
  monthly_request_limit = excluded.monthly_request_limit,
  monthly_token_limit = excluded.monthly_token_limit,
  rpm_limit = excluded.rpm_limit,
  max_output_tokens = excluded.max_output_tokens,
  enabled = excluded.enabled,
  auth_mode = excluded.auth_mode,
  service_key_hash = excluded.service_key_hash,
  allow_images = excluded.allow_images,
  max_request_bytes = excluded.max_request_bytes;
