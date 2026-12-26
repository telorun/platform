-- Scale to zero. `scale_to_zero` is what the deployer asked for, `scaled_to_zero` what its agent last reported of
-- whether the instances are stopped for want of connections, and `scale_error_message` and `scale_error_detail` say
-- why a scale or a start failed, beside `scale_error_code`. `scale_to_zero_limit` is what a target's agent makes of
-- it, `required`, `optional` or `unavailable`, as its last report and its features say.
ALTER TABLE environments ADD COLUMN scale_to_zero bigint NOT NULL DEFAULT 0;
ALTER TABLE environments ADD COLUMN scaled_to_zero bigint NOT NULL DEFAULT 0;
ALTER TABLE environments ADD COLUMN scale_error_message text;
ALTER TABLE environments ADD COLUMN scale_error_detail text;
ALTER TABLE targets ADD COLUMN scale_to_zero_limit text NOT NULL DEFAULT 'unavailable';
