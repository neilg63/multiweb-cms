//! The field registry: what custom fields each entity table and bundle has, and the checks that
//! their values pass before they are stored in `info`.

use std::fmt;

use laravel::db::{self, Json, Values};
use laravel::model::{create, model};
use laravel::time::Timestamp;
use laravel_jsonb::{Definition, FieldType, FieldValue, HasJsonInfo, field_name};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use soft_deletes::{SoftDeletes, soft_deletes};

/// The `cms_data_type` enum: what a field's value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, laravel::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DataType {
    Text,
    LongText,
    /// The editor's document, as a JSON object.
    RichText,
    Integer,
    Decimal,
    Boolean,
    Date,
    Datetime,
    /// Whole seconds.
    Duration,
    Email,
    Url,
    /// One of `options.choices`.
    Select,
    /// Any number of `options.choices`, each once.
    MultiSelect,
    /// The earlier project's `fk` and `fks`: ids of rows in `options.target`, with any metadata
    /// beside them. `{"id": 7}` for one, `{"label": "Related pictures", "ids": [7, 9]}` for a list.
    Reference,
    /// A media usage: `{"usage_id": "...", "item": 7}` and any overrides.
    MediaReference,
    /// A reference whose target is `tree_nodes` unless `options.target` names another table.
    TermReference,
    /// `{"lat": 32.54, "lng": 44.42}`.
    GeoPoint,
    /// An object of text parts, such as `line1`, `city` and `postcode`.
    Address,
    /// `{"amount": 1999, "currency": "GBP"}`, the amount in minor units.
    Money,
    /// Any JSON.
    Json,
}

/// The `custom_data_mode` enum of the earlier project: how a form presents the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, laravel::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DataMode {
    Data,
    SingleSelect,
    MultiSelect,
    Boolean,
    Freetext,
    Rating,
    Range,
}

/// A field's definition. It has no effect until it is attached with [`CustomField::attach`].
#[model]
pub struct CustomField {
    pub id: i64,
    /// The key in `info`, in snake case. One live field has each name.
    pub name: String,
    pub datatype: DataType,
    pub label: Option<String>,
    /// The choices and limits of the type: `choices`, `min`, `max`, `decimals`, `min_length`,
    /// `max_length`, or the `target` table of a reference.
    #[default]
    pub options: Json<Map<String, Value>>,
    pub mode: Option<DataMode>,
    pub order: Option<i32>,
    pub description: Option<String>,
    pub unit: Option<String>,
    pub format: Option<String>,
    /// What the field means to the kernel, such as `media.credit`.
    pub semantic: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(CustomField);

/// A kind of entity in one table, such as the `article` bundle of `content_items`.
#[model]
pub struct Bundle {
    pub id: i64,
    pub entity_table: String,
    pub machine_name: String,
    pub label: String,
    pub description: Option<String>,
    /// The stable public name, such as `Article`.
    pub api_name: String,
    #[default]
    pub api_exposed: bool,
    #[default]
    pub settings: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(Bundle);

/// A field attached to an entity table, for one bundle or for all of them.
#[model(table = "custom_fields_entity_config")]
pub struct FieldConfig {
    pub id: i64,
    pub custom_field_id: i64,
    pub entity_table: String,
    /// `None` for every bundle of the table.
    pub bundle: Option<String>,
    pub required: Option<bool>,
    /// How many values it holds: `1` for one, more for a list of up to that many, `-1` for a list
    /// of any length.
    #[default]
    pub cardinality: i32,
    #[default]
    pub translatable: bool,
    #[default]
    pub variant_fallback: String,
    /// Stored when the field is first saved without a value.
    pub default_value: Option<Json<Value>>,
    pub order: Option<i32>,
    #[default]
    pub visible: bool,
    /// Laid over the field's own options for this attachment.
    #[default]
    pub options: Json<Map<String, Value>>,
    pub api_name: Option<String>,
    #[default]
    pub api_read: bool,
    #[default]
    pub api_write: bool,
    pub deprecated_at: Option<Timestamp>,
    pub deprecation_reason: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(FieldConfig);

impl CustomField {
    /// Defines a field. `name` is stored in snake case.
    pub async fn define(name: &str, datatype: DataType, options: Map<String, Value>) -> laravel::Result<Self> {
        create!(CustomField { name: field_name(name), datatype, options: Json(options) }).await
    }

    /// The live field with this name.
    pub async fn named(name: &str) -> laravel::Result<Option<Self>> {
        CustomField::query().scope(CustomField::without_trashed).filter(CustomField::name.eq(field_name(name))).first().await
    }

    /// Attaches the field to a bundle of `entity_table`, or to all of them when `bundle` is `None`.
    /// Change the result to make it required, a list or translatable.
    pub async fn attach(&self, entity_table: &str, bundle: Option<&str>) -> laravel::Result<FieldConfig> {
        create!(FieldConfig { custom_field_id: self.id, entity_table, bundle: bundle.map(str::to_owned) }).await
    }
}

impl Bundle {
    /// Registers a bundle. Its public name is the machine name in Pascal case.
    pub async fn register(entity_table: &str, machine_name: &str, label: &str) -> laravel::Result<Self> {
        let api_name: String = machine_name.split('_').map(capitalise).collect();
        create!(Bundle { entity_table, machine_name, label, api_name }).await
    }

    /// The live bundle of `entity_table` with this machine name.
    pub async fn named(entity_table: &str, machine_name: &str) -> laravel::Result<Option<Self>> {
        Bundle::query()
            .scope(Bundle::without_trashed)
            .filter(Bundle::entity_table.eq(entity_table))
            .filter(Bundle::machine_name.eq(machine_name))
            .first()
            .await
    }
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Why custom fields were refused, by name. It responds with a `422`.
#[derive(Clone, Debug, PartialEq, Eq, laravel::errors::Status)]
#[status(422)]
pub struct FieldErrors(pub Vec<(String, String)>);

impl fmt::Display for FieldErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, reason)) in self.0.iter().enumerate() {
            let separator = if index == 0 { "" } else { "; " };
            write!(f, "{separator}{name}: {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for FieldErrors {}

/// One field as a bundle has it: the definition with the attachment's overrides applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub datatype: DataType,
    pub label: Option<String>,
    pub required: bool,
    pub cardinality: i32,
    pub translatable: bool,
    pub default_value: Option<Value>,
    /// The field's options, with the attachment's laid over them.
    pub options: Map<String, Value>,
    pub semantic: Option<String>,
    pub unit: Option<String>,
    pub format: Option<String>,
}

/// The fields of one entity table and bundle, in form order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Registry(Vec<Field>);

impl Registry {
    /// Uses fields from code.
    pub fn new(fields: Vec<Field>) -> Self {
        Self(fields)
    }

    /// Reads the fields attached to `entity_table`: those for every bundle, and those for `bundle`,
    /// which win where a field is attached both ways.
    ///
    /// # Errors
    /// With a `422` when `bundle` isn't registered for the table.
    pub async fn load(entity_table: &str, bundle: Option<&str>) -> laravel::Result<Self> {
        if let Some(bundle) = bundle
            && Bundle::named(entity_table, bundle).await?.is_none()
        {
            return Err(laravel::abort_with(422, format!("`{bundle}` isn't a bundle of {entity_table}")));
        }
        let rows = db::query!(
            r#"select f.name, f.datatype::text as datatype, f.label, f.options, f.semantic, f.unit, f.format,
                      c.options as config_options, c.required, c.cardinality, c.translatable, c.default_value
               from custom_fields_entity_config c
               join custom_fields f on f.id = c.custom_field_id
               where c.entity_table = {entity_table} and (c.bundle is null or c.bundle = {bundle})
                 and c.deleted_at is null and f.deleted_at is null
               order by coalesce(c."order", f."order") nulls last, c.bundle nulls first, c.id"#
        )
        .select()
        .await?;
        let mut fields: Vec<Field> = Vec::new();
        for row in rows {
            let datatype: String = row.try_get("datatype")?;
            let datatype = serde_json::from_value(Value::String(datatype)).map_err(|_| laravel::abort(500))?;
            let Json(mut options): Json<Map<String, Value>> = row.try_get("options")?;
            let Json(overrides): Json<Map<String, Value>> = row.try_get("config_options")?;
            options.extend(overrides);
            let default_value: Option<Json<Value>> = row.try_get("default_value")?;
            let field = Field {
                name: row.try_get("name")?,
                datatype,
                label: row.try_get("label")?,
                required: row.try_get::<Option<bool>>("required")?.unwrap_or(false),
                cardinality: row.try_get("cardinality")?,
                translatable: row.try_get("translatable")?,
                default_value: default_value.map(|value| value.0).filter(|value| !value.is_null()),
                options,
                semantic: row.try_get("semantic")?,
                unit: row.try_get("unit")?,
                format: row.try_get("format")?,
            };
            // The same order value on both attachments puts the bundle's own one second.
            fields.retain(|other| other.name != field.name);
            fields.push(field);
        }
        Ok(Self(fields))
    }

    /// The fields, in form order.
    pub fn fields(&self) -> &[Field] {
        &self.0
    }

    /// One field by name, in any case style.
    pub fn field(&self, name: &str) -> Option<&Field> {
        let name = field_name(name);
        self.0.iter().find(|field| field.name == name)
    }

    /// Turns names into snake case and casts each value to its field's type. A `null` stays, and
    /// means the field is to be removed.
    ///
    /// # Errors
    /// When a name isn't a field of the bundle or was sent twice, or a value doesn't fit. It
    /// reports every problem, not only the first.
    pub fn cast(&self, input: Map<String, Value>) -> Result<Map<String, Value>, FieldErrors> {
        let mut cast = Map::new();
        let mut errors = Vec::new();
        for (sent, value) in input {
            let name = field_name(&sent);
            let result = match self.field(&name) {
                _ if cast.contains_key(&name) => Err("the field was sent twice".to_owned()),
                None => Err("there is no such field here".to_owned()),
                Some(_) if value.is_null() => Ok(Value::Null),
                Some(field) => field.cast(&value),
            };
            match result {
                Ok(value) => drop(cast.insert(name, value)),
                Err(reason) => errors.push((if name.is_empty() { sent } else { name }, reason)),
            }
        }
        if errors.is_empty() { Ok(cast) } else { Err(FieldErrors(errors)) }
    }

    /// One stored field in its true type. See [`Field::read`].
    ///
    /// # Errors
    /// When the stored value doesn't fit the field's type.
    pub fn get(&self, info: &Map<String, Value>, name: &str) -> Result<Option<FieldValue>, FieldErrors> {
        let Some((field, stored)) = self.field(name).and_then(|field| Some((field, info.get(&field.name)?))) else {
            return Ok(None);
        };
        field.read(stored).map_err(|reason| FieldErrors(vec![(field.name.clone(), reason)]))
    }

    /// Adds the default of each field that `stored` doesn't have and `input` doesn't mention.
    pub fn add_defaults(&self, stored: &Map<String, Value>, input: &mut Map<String, Value>) {
        for field in &self.0 {
            if let Some(default) = &field.default_value
                && !stored.contains_key(&field.name)
                && !input.contains_key(&field.name)
            {
                input.insert(field.name.clone(), default.clone());
            }
        }
    }

    /// Checks that `info` has every required field.
    ///
    /// # Errors
    /// With each required field that is missing.
    pub fn require(&self, info: &Map<String, Value>) -> Result<(), FieldErrors> {
        let missing = self.0.iter().filter(|field| field.required && info.get(&field.name).is_none_or(Value::is_null));
        let errors: Vec<_> = missing.map(|field| (field.name.clone(), "a value is required".to_owned())).collect();
        if errors.is_empty() { Ok(()) } else { Err(FieldErrors(errors)) }
    }

    /// The same fields and one more, which replaces a field of the same name.
    #[must_use]
    pub fn with(mut self, field: Field) -> Self {
        self.0.retain(|other| other.name != field.name);
        self.0.push(field);
        self
    }

    /// Casts `input`, merges it into the model's stored fields, and returns them all. Call it in
    /// a transaction, so that a missing required field undoes the write.
    ///
    /// A field with the name of one of the model's columns is refused, unless it is in `beside`:
    /// a content item's display title is a field beside its `title` column.
    pub(crate) async fn save<M: HasJsonInfo + Sync>(
        &self,
        model: &M,
        stored: &Map<String, Value>,
        input: Map<String, Value>,
        beside: &[&str],
    ) -> laravel::Result<Map<String, Value>> {
        let mut input = self.cast(input)?;
        let is_column = |name: &String| M::META.columns.iter().any(|column| column.name == name) && !beside.contains(&name.as_str());
        let columns: Vec<_> = input.keys().filter(|name| is_column(name)).cloned().collect();
        if !columns.is_empty() {
            let reason = "this is a column of the model, not a custom field";
            return Err(FieldErrors(columns.into_iter().map(|name| (name, reason.to_owned())).collect()).into());
        }
        self.add_defaults(stored, &mut input);

        // As `laravel-jsonb`'s `save_info`: the row is locked while its fields are merged, so two
        // saves of different fields both keep theirs.
        let row = db::table(M::META.table).filter(M::META.key.expr().eq(model.info_key()));
        type Stored = Option<Json<Map<String, Value>>>;
        let current: Option<(Stored,)> = row.clone().select([M::INFO]).lock_for_update().first().await?;
        let Some((current,)) = current else {
            return Err(laravel::abort(404));
        };
        let mut info = current.map(|info| info.0).unwrap_or_default();
        for (name, value) in input {
            if value.is_null() {
                info.remove(&name);
            } else {
                info.insert(name, value);
            }
        }
        self.require(&info)?;
        let mut values = Values::new().set(M::INFO, Json(info.clone()));
        if let Some(updated_at) = M::META.updated_at {
            values = values.set(updated_at.name, Timestamp::now());
        }
        row.update(values).await?;
        Ok(info)
    }
}

impl Field {
    /// A plain text field without options.
    pub fn text(name: &str) -> Self {
        Self {
            name: field_name(name),
            datatype: DataType::Text,
            label: None,
            required: false,
            cardinality: 1,
            translatable: true,
            default_value: None,
            options: Map::new(),
            semantic: None,
            unit: None,
            format: None,
        }
    }

    /// Casts a value to the field's type: one value, or a list of them when the cardinality isn't 1.
    ///
    /// # Errors
    /// With the reason the value doesn't fit.
    pub fn cast(&self, value: &Value) -> Result<Value, String> {
        if self.is_reference() {
            return self.reference(value);
        }
        if self.cardinality == 1 || self.datatype == DataType::MultiSelect {
            return self.cast_one(value);
        }
        let Value::Array(items) = value else {
            return Err("expected a list".to_owned());
        };
        if self.cardinality > 1 && items.len() > self.cardinality.unsigned_abs() as usize {
            return Err(format!("at most {} values", self.cardinality));
        }
        items.iter().map(|item| self.cast_one(item)).collect::<Result<Vec<_>, _>>().map(Value::Array)
    }

    fn cast_one(&self, value: &Value) -> Result<Value, String> {
        match self.datatype {
            DataType::Text | DataType::LongText => self.cast_text(value).map(Value::String),
            DataType::RichText => value.is_object().then(|| value.clone()).ok_or_else(|| "expected the editor's document".to_owned()),
            DataType::Integer => self.scalar(FieldType::Int, &["min", "max"], value),
            DataType::Decimal => self.scalar(FieldType::Float, &["min", "max", "decimals", "excess"], value),
            DataType::Boolean => self.scalar(FieldType::Bool, &[], value),
            DataType::Date => self.scalar(FieldType::Date, &[], value),
            DataType::Datetime => self.scalar(FieldType::Datetime, &[], value),
            DataType::Duration => match whole(value) {
                Some(seconds) if seconds >= 0 => Ok(json!(seconds)),
                _ => Err("expected a whole number of seconds".to_owned()),
            },
            DataType::Email => email(value),
            DataType::Url => url(value),
            DataType::Select => self.choice(value),
            DataType::MultiSelect => {
                let Value::Array(items) = value else {
                    return Err("expected a list of choices".to_owned());
                };
                let mut chosen: Vec<Value> = Vec::new();
                for item in items {
                    let choice = self.choice(item)?;
                    if !chosen.contains(&choice) {
                        chosen.push(choice);
                    }
                }
                Ok(Value::Array(chosen))
            }
            DataType::Reference | DataType::TermReference => self.reference(value),
            DataType::MediaReference => media_usage(value),
            DataType::GeoPoint => geo_point(value),
            DataType::Address => match value {
                Value::Object(parts) if parts.values().all(|part| part.is_string() || part.is_null()) => Ok(value.clone()),
                _ => Err("expected an object of text parts".to_owned()),
            },
            DataType::Money => money(value),
            DataType::Json => Ok(value.clone()),
        }
    }

    /// Casts with the earlier project's rules for the type, which read text such as `"7"` from a
    /// form and put a datetime in one form.
    fn scalar(&self, field_type: FieldType, rules: &[&str], value: &Value) -> Result<Value, String> {
        if value.is_object() || value.is_array() {
            return Err("expected one value".to_owned());
        }
        let rules: Map<String, Value> = rules.iter().filter_map(|rule| Some(((*rule).to_owned(), self.options.get(*rule)?.clone()))).collect();
        let definition = Definition::new(field_type, &Value::Object(rules)).map_err(|error| error.to_string())?;
        definition.accept(value).map(|value| json!(value)).map_err(|error| error.to_string())
    }

    fn cast_text(&self, value: &Value) -> Result<String, String> {
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => return Err("expected text".to_owned()),
        };
        let length = text.chars().count() as u64;
        let limit = |name: &str| self.options.get(name).and_then(Value::as_u64);
        if limit("min_length").is_some_and(|min| length < min) {
            return Err(format!("at least {} characters", limit("min_length").unwrap_or_default()));
        }
        if limit("max_length").is_some_and(|max| length > max) {
            return Err(format!("at most {} characters", limit("max_length").unwrap_or_default()));
        }
        Ok(text)
    }

    /// `options.choices` is a list of values, or of `{"value": ..., "label": ...}`.
    fn choice(&self, value: &Value) -> Result<Value, String> {
        let choices = self.options.get("choices").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let offered = choices.iter().any(|choice| choice.get("value").unwrap_or(choice) == value);
        if offered && !value.is_object() { Ok(value.clone()) } else { Err("it isn't one of the choices".to_owned()) }
    }

    /// Whether the value is ids of rows in another table.
    pub fn is_reference(&self) -> bool {
        matches!(self.datatype, DataType::Reference | DataType::TermReference)
    }

    /// The table a reference points into: `options.target`, or `tree_nodes` for a term.
    pub fn target(&self) -> Option<&str> {
        let named = self.options.get("target").and_then(Value::as_str);
        named.or((self.datatype == DataType::TermReference).then_some("tree_nodes")).filter(|_| self.is_reference())
    }

    /// The ids in a stored reference, in order.
    pub fn reference_ids(&self, stored: &Value) -> Vec<i64> {
        let ids = stored.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_i64);
        ids.chain(stored.get("id").and_then(Value::as_i64)).collect()
    }

    /// Accepts an id, a list of ids, or an object with `id` or `ids` and any metadata, and stores
    /// the object form. `items` and `item` are what [`expand`](super::reference::expand) adds, so
    /// they are never stored.
    fn reference(&self, value: &Value) -> Result<Value, String> {
        if self.target().is_none() {
            return Err("the field has no target table".to_owned());
        }
        let mut stored = match value {
            Value::Object(parts) => parts.clone(),
            _ => Map::new(),
        };
        let sent = match value {
            Value::Object(parts) => parts.get("ids").or_else(|| parts.get("id")).cloned(),
            other => Some(other.clone()),
        };
        for key in ["id", "ids", "item", "items"] {
            stored.remove(key);
        }
        let sent: Option<Vec<i64>> = match &sent {
            Some(Value::Array(ids)) => ids.iter().map(whole).collect(),
            Some(id) => whole(id).map(|id| vec![id]),
            None => None,
        };
        let mut ids: Vec<i64> = Vec::new();
        for id in sent.ok_or_else(|| "expected an id or a list of ids".to_owned())? {
            if id <= 0 {
                return Err("an id is a positive whole number".to_owned());
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        match (self.cardinality, ids.as_slice()) {
            (1, [id]) => drop(stored.insert("id".to_owned(), json!(id))),
            (1, _) => return Err("expected one id".to_owned()),
            (most, _) if most > 1 && ids.len() > most.unsigned_abs() as usize => return Err(format!("at most {most} ids")),
            _ => drop(stored.insert("ids".to_owned(), json!(ids))),
        }
        Ok(Value::Object(stored))
    }

    /// A stored value in its true type: a date or datetime that JSON holds as text becomes a
    /// `Date` or a `Timestamp`, and a reference becomes `Fk` or `Fks`. `None` for a missing value
    /// and for the types that are JSON objects anyway.
    ///
    /// # Errors
    /// When the stored value doesn't fit the type, such as one saved before the field changed.
    pub fn read(&self, stored: &Value) -> Result<Option<FieldValue>, String> {
        if stored.is_null() {
            return Ok(None);
        }
        if self.is_reference() {
            let ids = self.reference_ids(stored);
            return Ok(Some(match (self.cardinality, ids.as_slice()) {
                (1, [id]) => FieldValue::Fk(*id),
                (1, _) => return Err("expected one id".to_owned()),
                _ => FieldValue::Fks(ids),
            }));
        }
        let field_type = match self.datatype {
            DataType::Text | DataType::LongText | DataType::Email | DataType::Url | DataType::Select => FieldType::String,
            DataType::Integer | DataType::Duration => FieldType::Int,
            DataType::Decimal => FieldType::Float,
            DataType::Boolean => FieldType::Bool,
            DataType::Date => FieldType::Date,
            DataType::Datetime => FieldType::Datetime,
            _ => return Ok(None),
        };
        if self.cardinality != 1 {
            return Ok(None);
        }
        Definition::of(field_type).accept(stored).map(Some).map_err(|error| error.to_string())
    }
}

/// A whole number, sent as one or as text.
fn whole(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn email(value: &Value) -> Result<Value, String> {
    let text = value.as_str().map(|text| text.trim().to_lowercase()).unwrap_or_default();
    let valid = match text.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty() && !domain.contains('@') && domain.split('.').count() > 1 && domain.split('.').all(|label| !label.is_empty())
        }
        None => false,
    };
    if valid && !text.contains(char::is_whitespace) { Ok(Value::String(text)) } else { Err("expected an email address".to_owned()) }
}

/// An absolute `http` or `https` address, or a path on this site.
fn url(value: &Value) -> Result<Value, String> {
    let text = value.as_str().map(str::trim).unwrap_or_default();
    let host = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
    let valid = host.is_some_and(|host| !host.is_empty() && !host.starts_with('/')) || (text.starts_with('/') && !text.starts_with("//"));
    if valid && !text.contains(char::is_whitespace) { Ok(json!(text)) } else { Err("expected a web address or a path".to_owned()) }
}

/// A bare id becomes a usage with a new `usage_id`. `sync_usages` checks that the asset exists.
fn media_usage(value: &Value) -> Result<Value, String> {
    match value {
        Value::Object(usage) if usage.get("usage_id").is_some_and(Value::is_string) && usage.get("item").is_some_and(Value::is_i64) => Ok(value.clone()),
        Value::Object(_) => Err("expected a usage with `usage_id` and `item`".to_owned()),
        other => match whole(other) {
            Some(item) if item > 0 => Ok(json!({ "usage_id": laravel::str::uuid7().to_string(), "item": item })),
            _ => Err("expected a media usage or the id of a media item".to_owned()),
        },
    }
}

fn geo_point(value: &Value) -> Result<Value, String> {
    let lat = value.get("lat").and_then(number);
    let lng = value.get("lng").or_else(|| value.get("lon")).and_then(number);
    match (lat, lng) {
        (Some(lat), Some(lng)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lng) => Ok(json!({ "lat": lat, "lng": lng })),
        _ => Err("expected `lat` from -90 to 90 and `lng` from -180 to 180".to_owned()),
    }
}

fn money(value: &Value) -> Result<Value, String> {
    let amount = value.get("amount").and_then(whole);
    let currency = value.get("currency").and_then(Value::as_str).map(str::to_uppercase);
    match (amount, currency) {
        (Some(amount), Some(currency)) if currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase()) => {
            Ok(json!({ "amount": amount, "currency": currency }))
        }
        _ => Err("expected `amount` in minor units and a three-letter `currency`".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(datatype: DataType, cardinality: i32, options: Value) -> Field {
        let Value::Object(options) = options else { panic!("not an object") };
        Field {
            name: "f".to_owned(),
            datatype,
            label: None,
            required: false,
            cardinality,
            translatable: false,
            default_value: None,
            options,
            semantic: None,
            unit: None,
            format: None,
        }
    }

    #[test]
    fn values_are_cast_to_their_type() {
        assert_eq!(field(DataType::Integer, 1, json!({ "min": 1 })).cast(&json!("7")), Ok(json!(7)));
        assert!(field(DataType::Integer, 1, json!({ "min": 1 })).cast(&json!(0)).is_err());
        assert!(field(DataType::Text, 1, json!({ "max_length": 3 })).cast(&json!("four")).is_err());
        assert!(field(DataType::Date, 1, json!({})).cast(&json!("2026-13-01")).is_err());
        assert_eq!(field(DataType::Email, 1, json!({})).cast(&json!(" Ada@Example.com ")), Ok(json!("ada@example.com")));
        assert!(field(DataType::Email, 1, json!({})).cast(&json!("ada@example")).is_err());
        assert_eq!(field(DataType::Url, 1, json!({})).cast(&json!("/about")), Ok(json!("/about")));
        assert!(field(DataType::Url, 1, json!({})).cast(&json!("javascript:alert(1)")).is_err());
        assert_eq!(
            field(DataType::Money, 1, json!({})).cast(&json!({ "amount": "1999", "currency": "gbp" })),
            Ok(json!({ "amount": 1999, "currency": "GBP" }))
        );
        assert!(field(DataType::GeoPoint, 1, json!({})).cast(&json!({ "lat": 91, "lng": 0 })).is_err());

        // JSON holds a date as text; reading it through the field gives the true type.
        let date = field(DataType::Date, 1, json!({})).read(&json!("2026-12-28")).expect("it fits");
        assert!(matches!(date, Some(FieldValue::Date(date)) if date.year() == 2026));
        let moment = field(DataType::Datetime, 1, json!({})).read(&json!("2026-12-28T09:30:00Z")).expect("it fits");
        assert!(matches!(moment, Some(FieldValue::Datetime(_))));
        assert_eq!(field(DataType::RichText, 1, json!({})).read(&json!({ "root": {} })), Ok(None));
    }

    #[test]
    fn choices_references_and_lists() {
        let colour = json!({ "choices": ["red", { "value": "blue", "label": "Blue" }] });
        assert_eq!(field(DataType::Select, 1, colour.clone()).cast(&json!("blue")), Ok(json!("blue")));
        assert!(field(DataType::Select, 1, colour.clone()).cast(&json!("green")).is_err());
        assert_eq!(field(DataType::MultiSelect, 1, colour).cast(&json!(["red", "blue", "red"])), Ok(json!(["red", "blue"])));

        // A list of references keeps its metadata beside the ids, each id once.
        let related = field(DataType::Reference, -1, json!({ "target": "content_items" }));
        assert_eq!(related.cast(&json!([7, "9", 7])), Ok(json!({ "ids": [7, 9] })));
        let labelled = related.cast(&json!({ "label": "Related pictures", "ids": [7], "items": [{ "id": 7 }] })).expect("it fits");
        assert_eq!(labelled, json!({ "label": "Related pictures", "ids": [7] }));
        assert_eq!(related.read(&labelled), Ok(Some(FieldValue::Fks(vec![7]))));
        assert!(related.cast(&json!({ "label": "No ids" })).is_err());
        assert!(field(DataType::Reference, -1, json!({})).cast(&json!([7])).is_err(), "it has no target");

        let author = field(DataType::Reference, 1, json!({ "target": "users" }));
        assert_eq!(author.cast(&json!(7)), Ok(json!({ "id": 7 })));
        assert!(author.cast(&json!([7, 9])).is_err());
        assert_eq!(author.read(&json!({ "id": 7 })), Ok(Some(FieldValue::Fk(7))));
        assert_eq!(field(DataType::TermReference, 1, json!({})).target(), Some("tree_nodes"));
        assert!(field(DataType::Integer, 2, json!({})).cast(&json!([1, 2, 3])).is_err());

        let usage = field(DataType::MediaReference, 1, json!({})).cast(&json!(7)).expect("a bare id is a usage");
        assert_eq!(usage["item"], json!(7));
        assert!(usage["usage_id"].is_string());
    }
}
