-- Verbivium の週 1 回の投稿の検査を、サーバー方式（auth_mode='service'）で Nuntius（D1 は hikyaku）へ登録する。
-- 鍵の平文は secrets.json の verbivium.nuntius_service_key にあり、ここには SHA-256（base64url）だけを置く。
--   Nuntius のリポジトリで: wrangler d1 execute hikyaku --remote --file=<このファイルの絶対パス>
-- 上限は、月に 150 回・1,200 万 token・毎分 30 回・出力 8,000 token。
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
  150, 12000000, 30, 8000,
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
