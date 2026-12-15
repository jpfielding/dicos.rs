//! Contributing Equipment Sequence (PS3.3 C.12.1, 10.1 and 10.29).
use crate::{
    attributes::value_count, dimensions::sequence, modality::invalid, tag, CodedEntry, Dataset,
    DicosError, Tag, Value, Vr,
};

fn items(ds: &Dataset, key: Tag) -> Result<&[Dataset], DicosError> {
    sequence(ds, key)?
        .filter(|items| !items.is_empty())
        .ok_or_else(|| invalid(key, "expected at least one item"))
}

fn one_code(ds: &Dataset, key: Tag) -> Result<(), DicosError> {
    let [code] = items(ds, key)? else {
        return Err(invalid(key, "expected exactly one code"));
    };
    code.validate_code_item()
}

fn required_text(ds: &Dataset, key: Tag, vr: Vr) -> Result<(), DicosError> {
    let valid = ds.get(key).is_some_and(|e| {
        e.vr == vr
            && value_count(e) == Ok(1)
            && e.value.as_str().is_some_and(|s| !s.trim().is_empty())
    });
    if !valid {
        return Err(invalid(key, "expected one nonempty text value"));
    }
    Ok(())
}

fn check_item(item: &Dataset) -> Result<(), DicosError> {
    required_text(item, tag::MANUFACTURER, Vr::LO)?;
    one_code(item, tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE)?;
    item.validate_equipment()?;
    item.date_time(tag::CONTRIBUTION_DATE_TIME)?;
    if item.contains(tag::INSTITUTIONAL_DEPARTMENT_TYPE_CODE_SEQUENCE) {
        one_code(item, tag::INSTITUTIONAL_DEPARTMENT_TYPE_CODE_SEQUENCE)?;
    }
    if item.contains(tag::OPERATOR_IDENTIFICATION_SEQUENCE) {
        let operators = items(item, tag::OPERATOR_IDENTIFICATION_SEQUENCE)?;
        if let Some(names) = item.get(tag::OPERATORS_NAME) {
            let count = value_count(names).map_err(|e| invalid(names.tag, &e))?;
            if names.vr != Vr::PN || (count != 0 && count != operators.len()) {
                return Err(invalid(
                    names.tag,
                    "expected one name per identified operator",
                ));
            }
        }
        for operator in operators {
            for code in items(operator, tag::PERSON_IDENTIFICATION_CODE_SEQUENCE)? {
                code.validate_code_item()?;
            }
            if operator.contains(tag::INSTITUTION_CODE_SEQUENCE) {
                one_code(operator, tag::INSTITUTION_CODE_SEQUENCE)?;
            } else {
                required_text(operator, tag::INSTITUTION_NAME, Vr::LO)?;
            }
        }
    }
    Ok(())
}

impl Dataset {
    // General Equipment and contributing equipment share these fields.
    pub(crate) fn validate_equipment(&self) -> Result<(), DicosError> {
        self.visit_calibrations(|_| {})?;
        if self.contains(tag::UDI_SEQUENCE) {
            for device in items(self, tag::UDI_SEQUENCE)? {
                required_text(device, tag::UNIQUE_DEVICE_IDENTIFIER, Vr::UT)?;
            }
        }
        Ok(())
    }

    /// Borrow the contributing equipment in recorded order. Missing history
    /// returns an empty slice. Use the raw sequence to inspect invalid entries.
    pub fn contributing_equipment(&self) -> Result<&[Dataset], DicosError> {
        let key = tag::CONTRIBUTING_EQUIPMENT_SEQUENCE;
        if !self.contains(key) {
            return Ok(&[]);
        }
        let history = items(self, key)?;
        for (index, item) in history.iter().enumerate() {
            check_item(item).map_err(|mut error| {
                if let DicosError::InvalidValue { reason, .. } = &mut error {
                    *reason = format!("{key}[{index}]/{}", reason);
                }
                error
            })?;
        }
        Ok(history)
    }

    /// Append one contributor after validating the existing history and new
    /// required fields. The returned item can be filled with optional attributes.
    pub fn add_contributing_equipment(
        &mut self,
        manufacturer: &str,
        purpose: &CodedEntry<'_>,
    ) -> Result<&mut Dataset, DicosError> {
        let mut code = Dataset::new();
        code.set_coded_entry(purpose)?;
        let mut item = Dataset::new();
        item.put_string(tag::MANUFACTURER, Vr::LO, manufacturer);
        item.put_sequence(tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE, vec![code]);
        check_item(&item)?;
        let key = tag::CONTRIBUTING_EQUIPMENT_SEQUENCE;
        if self.contributing_equipment()?.is_empty() {
            self.put_sequence(key, Vec::new());
        }
        let Some(Value::Sequence(history)) = self.get_mut(key).map(|e| &mut e.value) else {
            return Err(invalid(key, "expected equipment sequence"));
        };
        history.push(item);
        Ok(history.last_mut().expect("just appended"))
    }
}
