use crate::cipher::aes_encrypt_base64;
use crate::client::Chaoxing;
use regex::Regex;

impl Chaoxing {
    pub async fn validate_cookie_session(&self) -> bool {
        if self.get_cookie("_uid").is_none() {
            return false;
        }
        let form = vec![
            ("courseType".to_string(), "1".to_string()),
            ("courseFolderId".to_string(), "0".to_string()),
            ("query".to_string(), String::new()),
            ("superstarClass".to_string(), "0".to_string()),
        ];
        match self
            .post_form(
                "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata",
                &[],
                &form,
                &[],
                8,
            )
            .await
        {
            Ok(resp) => {
                if resp.status != 200 {
                    return false;
                }
                if resp.text.contains("passport2.chaoxing.com") {
                    return false;
                }
                if resp.text.to_lowercase().contains("login") {
                    return false;
                }
                true
            }
            Err(_) => false,
        }
    }

    pub async fn get_name(&self) -> String {
        let resp = self
            .get(
                "https://passport2.chaoxing.com/mooc/accountManage",
                &[],
                &[],
                10,
            )
            .await;
        if let Ok(r) = resp {
            if r.status == 200 {
                if let Ok(re) = Regex::new(r#"id="messageName"\s+value="([^"]*)""#) {
                    if let Some(c) = re.captures(&r.text) {
                        return c[1].trim().to_string();
                    }
                }
            }
        }
        String::new()
    }

    pub async fn login(&self, use_cookies: bool) -> (bool, String) {
        if use_cookies {
            self.load_cookies_from_config();
            self.migrate_legacy_cookie_file();
            if self.validate_cookie_session().await {
                let name = self.get_name().await;
                if !name.is_empty() {
                    log::info!("当前登录用户: {name}");
                }
                return (true, "登录成功".to_string());
            }
            if !self.has_credentials() {
                return (
                    false,
                    "cookies 已失效，请更新 cookies 或提供账号密码".to_string(),
                );
            }
            log::warn!("cookies 已失效，回退到账号密码登录");
        }

        let username = self.username.read().unwrap().clone();
        let password = self.password.read().unwrap().clone();
        if username.is_empty() || password.is_empty() {
            return (false, "账号或密码为空".to_string());
        }
        let form = vec![
            ("fid".to_string(), "-1".to_string()),
            ("uname".to_string(), aes_encrypt_base64(&username)),
            ("password".to_string(), aes_encrypt_base64(&password)),
            (
                "refer".to_string(),
                "https%3A%2F%2Fi.chaoxing.com".to_string(),
            ),
            ("t".to_string(), "True".to_string()),
            ("forbidotherlogin".to_string(), "0".to_string()),
            ("validate".to_string(), String::new()),
            ("doubleFactorLogin".to_string(), "0".to_string()),
            ("independentId".to_string(), "0".to_string()),
        ];
        let resp = self
            .post_form(
                "https://passport2.chaoxing.com/fanyalogin",
                &[],
                &form,
                &[],
                20,
            )
            .await;
        match resp {
            Ok(r) => {
                let v: serde_json::Value = match serde_json::from_str(&r.text) {
                    Ok(v) => v,
                    Err(e) => return (false, format!("登录响应解析失败: {e}")),
                };
                let status_ok = v.get("status").and_then(|s| s.as_bool()).unwrap_or(false)
                    || v.get("status").and_then(|s| s.as_i64()).unwrap_or(0) == 1;
                if r.ok() && status_ok {
                    self.save_cookies_to_config();
                    let name = self.get_name().await;
                    if !name.is_empty() {
                        log::info!("当前登录用户: {name}");
                    }
                    (true, "登录成功".to_string())
                } else {
                    let msg = v
                        .get("msg2")
                        .map(|m| match m {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_else(|| "未知登录错误".to_string());
                    (false, msg)
                }
            }
            Err(e) => (false, format!("登录请求异常: {e}")),
        }
    }

    pub async fn relogin_if_needed(&self) -> bool {
        let _guard = self.relogin_lock.lock().await;
        if self.validate_cookie_session().await {
            return true;
        }
        if self.has_credentials() {
            let (ok, _) = self.login(false).await;
            if ok {
                return true;
            }
        }
        false
    }
}
