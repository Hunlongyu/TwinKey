use nsh::jni::{
    JNIEnv,
    errors::Result as JniResult,
    objects::{JByteArray, JClass, JObject, JString, JValue},
};
use std::path::PathBuf;
use twinkey_core::account::Result;
use twinkey_core::language::text as tr;
use zeroize::Zeroizing;

fn with_bridge<T>(
    f: impl for<'a> FnOnce(&mut JNIEnv<'a>, JClass<'a>) -> JniResult<T>,
) -> Result<T> {
    nsh::with_env(|env| {
        // NSH owns this application-context global reference for the process lifetime.
        let ctx = unsafe { JObject::from_raw(ndk_context::android_context().context().cast()) };
        let loader = env
            .call_method(&ctx, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
            .l()?;
        let name = env.new_string("io.github.hunlongyu.twinkey.VaultPlatform")?;
        let class = env
            .call_method(
                loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        f(env, class.into())
    })
    .map_err(|_| {
        tr(
            "Android 系统操作失败，请重试。",
            "Android system operation failed. Try again.",
        )
        .into()
    })
}

pub fn vault_path() -> Result<PathBuf> {
    with_bridge(|env, cls| {
        let value = JString::from(
            env.call_static_method(cls, "vaultPath", "()Ljava/lang/String;", &[])?
                .l()?,
        );
        Ok(PathBuf::from(String::from(env.get_string(&value)?)))
    })
}

pub fn device_key(input: &[u8], wrap: bool) -> Result<Zeroizing<Vec<u8>>> {
    with_bridge(|env, cls| {
        let input = env.byte_array_from_slice(input)?;
        let data = env
            .call_static_method(
                cls,
                "deviceKey",
                "([BZ)[B",
                &[JValue::Object(&input), JValue::Bool(wrap.into())],
            )?
            .l()?;
        let array = JByteArray::from(data);
        let bytes = Zeroizing::new(env.convert_byte_array(&array)?);
        if !wrap {
            env.set_byte_array_region(&array, 0, &[0; 32])?;
        }
        Ok(bytes)
    })
    .map_err(|_| {
        tr(
            "无法使用此设备的安全密钥。请检查设备状态，或从加密备份恢复。",
            "Device security key unavailable. Check device status or restore an encrypted backup.",
        )
        .into()
    })
}

pub fn copy_code(code: &str, seconds: u32) -> Result<()> {
    with_bridge(|env, cls| {
        let code = env.new_string(code)?;
        env.call_static_method(
            cls,
            "copyCode",
            "(Ljava/lang/String;I)V",
            &[JValue::Object(&code), JValue::Int(seconds as i32)],
        )?;
        Ok(())
    })
}

pub async fn choose_document(mime: &str, create: bool) -> Result<Option<String>> {
    let started = nsh::with_env(|env| {
        let action = env.new_string(if create {
            "android.intent.action.CREATE_DOCUMENT"
        } else {
            "android.intent.action.OPEN_DOCUMENT"
        })?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&action)],
        )?;
        let category = env.new_string("android.intent.category.OPENABLE")?;
        env.call_method(
            &intent,
            "addCategory",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&category)],
        )?;
        let mime = env.new_string(mime)?;
        env.call_method(
            &intent,
            "setType",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&mime)],
        )?;
        if create {
            let title = env.new_string("android.intent.extra.TITLE")?;
            let name = env.new_string("TwinKey-backup.twinkey")?;
            env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&title), JValue::Object(&name)],
            )?;
        }
        type Answer =
            std::result::Result<nsh::activity::ActivityResult, nsh::activity::ActivityError>;
        let answer: std::pin::Pin<Box<dyn Future<Output = Answer> + Send>> =
            Box::pin(nsh::activity::start_for_result(env, &intent));
        Ok(answer)
    })
    .map_err(|_| {
        tr(
            "无法打开系统文件选择器。",
            "Could not open system file picker.",
        )
    })?;
    let result = started
        .await
        .map_err(|_| tr("文件选择被中断。", "File selection interrupted."))?;
    if result.code != nsh::activity::RESULT_OK {
        return Ok(None);
    }
    let data = result.data.ok_or(tr("未收到文件。", "No file received."))?;
    nsh::with_env(|env| {
        let uri = env
            .call_method(data.as_obj(), "getDataString", "()Ljava/lang/String;", &[])?
            .l()?;
        if uri.is_null() {
            return Ok(None);
        }
        Ok(Some(String::from(env.get_string(&JString::from(uri))?)))
    })
    .map_err(|_| tr("无法读取所选文件。", "Could not read selected file.").into())
}

pub fn read_document(uri: &str, limit: i32) -> Result<Zeroizing<Vec<u8>>> {
    with_bridge(|env, cls| {
        let uri = env.new_string(uri)?;
        let bytes = env
            .call_static_method(
                cls,
                "readDocument",
                "(Ljava/lang/String;I)[B",
                &[JValue::Object(&uri), JValue::Int(limit)],
            )?
            .l()?;
        Ok(Zeroizing::new(
            env.convert_byte_array(JByteArray::from(bytes))?,
        ))
    })
    .map_err(|_| {
        tr(
            "无法读取文件，或文件大小超过限制。",
            "Could not read file or file exceeds size limit.",
        )
        .into()
    })
}

pub fn write_document(uri: &str, ciphertext: &[u8]) -> Result<()> {
    with_bridge(|env, cls| {
        let uri = env.new_string(uri)?;
        let data = env.byte_array_from_slice(ciphertext)?;
        env.call_static_method(
            cls,
            "writeDocument",
            "(Ljava/lang/String;[B)V",
            &[JValue::Object(&uri), JValue::Object(&data)],
        )?;
        Ok(())
    })
}

// The system verifier needs the application's class loader, including on HTTP worker threads.
pub fn init_tls() -> Result<()> {
    nsh::with_env(|env| {
        let mut frame = unsafe { jni_verifier::EnvUnowned::from_raw(env.get_raw().cast()) };
        Ok(matches!(
            frame
                .with_env(|env| {
                    let ctx = unsafe {
                        jni_verifier::objects::JObject::from_raw(
                            env,
                            ndk_context::android_context().context().cast(),
                        )
                    };
                    rustls_platform_verifier::android::init_with_env(env, ctx)
                })
                .into_outcome(),
            jni_verifier::Outcome::Ok(())
        ))
    })
    .ok()
    .filter(|ok| *ok)
    .map(|_| ())
    .ok_or_else(|| {
        tr(
            "无法初始化 Android 系统证书验证。",
            "Could not initialize Android certificate verification.",
        )
        .into()
    })
}
